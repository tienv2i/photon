//! Dockable, collapsible, resizable, and floating right panels (`Layers` & `History`)
//! built directly on shared `comp_egui_kit::sidebar` primitives.

use std::collections::HashMap;

use comp_egui_kit::sidebar::MIN_SIDEBAR_PANEL_HEIGHT;
use comp_egui_kit::size_binding::{SizeBindingNode, width_height_ratio};
use comp_egui_kit::{
    ButtonVariant, DesignTokens, FloatingPanelPlacement, Icon, PanelChrome, PluginJobProgress,
    PluginPanelActionView, PluginPanelOutcome, PluginPanelSemanticItem, PluginPanelViewModel,
    PluginParamField, PluginParamKind, PluginParamRule, PopupMenuEntry, PopupMenuItem,
    PopupMenuOptions, RATIO_PRESETS, ScrubberSpec, SegmentOption, SidebarDockStyle,
    SidebarPanelOutcome, SidebarPanelSpec, SidebarPanelTab, SidebarSide, SidebarTabDrop,
    TabbedSidebarDockState, active_palette, button, fit_ratio_to_grid, floating_panel_tabbed,
    format_ratio, labeled_scrubber, lora_presets_for, paint_alpha_checkerboard, paint_icon,
    popup_menu_with_options, render_plugin_panel_body, segmented_control_sized, setting_row,
    setting_toggle_row, sidebar_container_side_styled, sidebar_panel_tabbed,
    sidebar_seamless_splitter, sidebar_spring, sidebar_spring_reserving, toggle_switch,
    toolbar_icon_button, truncated_label,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use editor_core::{SharedDocumentStore, fetch_layer_mask_thumbnail, fetch_layer_thumbnail};
use editor_protocol::{
    AdjustmentSpec, AlignAxis, AlignKind, AlignReference, BlendMode, DocumentId, DocumentSummary,
    EditorCommand, EditorObjectRef, EditorResample, EditorState, EditorTool, GradientKind,
    GradientRepeat, LayerEditTarget, LayerId, LayerKind, LayerMaskMode, LayerProperties,
    LayerSummary, LiquifyMode, SelectionMode, TextAlign, TextLayerSpec, VectorGeometry, VectorItem,
    VectorItemId, VectorStrokeAlign, VectorStrokeStyle,
};
use egui::{
    Color32, ColorImage, ComboBox, CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke,
    TextureHandle, TextureOptions, Ui, Vec2,
};

use super::vector_transform_overlay::{
    VectorCanvasState, align_selected_objects, clear_path_node_selection, clear_vector_selection,
    collect_path_anchor_refs, distribute_selected_objects_spacing, primary_selected_object,
    selected_vector_items, selected_vector_refs, set_selected_layer_objects,
    set_selected_path_nodes, set_selected_vector_items, transform_selected_nodes_targets,
};
use super::{
    AlignToolOptions, ColorPickerTarget, CropAnchor, CropToolState, EditorUiIntent,
    FillToolOptions, GradientDraftState, GradientPresetKind, GradientToolOptions,
    LayerContextTarget, LiquifyToolOptions, MaskViewMode, ObjectSelectMode, ObjectSelectOptions,
    PaintToolOptions, PasteOptionsState, PenDraftState, SelectionToolOptions, ShapeKind,
    ShapeOutputMode, ShapeToolOptions, TOOLBAR_BTN_SIZE, TextToolOptions, TransformMode,
    TransformSession, push_semantic,
};
use crate::ui_prefs::{EditorUiPrefs, RIGHT_DOCK_PANEL_IDS};

pub type LayerThumbTextureMap = HashMap<(DocumentId, LayerId), (u64, TextureHandle)>;

pub struct LayersPanelUiState<'a> {
    pub doc_store: &'a SharedDocumentStore,
    pub thumbs: &'a mut LayerThumbTextureMap,
    pub mask_thumbs: &'a mut LayerThumbTextureMap,
    pub drag_reorder_layer: &'a mut Option<LayerId>,
    pub drag_mask_layer: &'a mut Option<LayerId>,
    pub drag_reorder_item: &'a mut Option<(LayerId, editor_protocol::VectorItemId)>,
    pub expanded_vector_layers: &'a mut std::collections::HashSet<LayerId>,
    pub rename_vector_item: &'a mut Option<(LayerId, editor_protocol::VectorItemId, String)>,
    pub opacity_gesture_id: &'a mut Option<String>,
    pub next_gesture_seq: &'a mut u64,
}

/// Detach a single tab into its own floating group. A group that already holds only this tab
/// just toggles floating state instead of splitting into an identical second group.
fn float_tab_in_dock(dock: &mut TabbedSidebarDockState, tab_id: &str) {
    let Some(gi) = dock.group_of(tab_id) else {
        return;
    };
    if dock.groups[gi].tabs.len() > 1 {
        if dock.split_tab_to_new_group(tab_id, gi + 1)
            && let Some(ni) = dock.group_of(tab_id)
        {
            let floating_gid = dock.groups[ni].id.clone();
            dock.set_floating(&floating_gid, true);
        }
    } else {
        let gid = dock.groups[gi].id.clone();
        let next = !dock.is_floating(&gid);
        dock.set_floating(&gid, next);
    }
}

/// Apply a completed tab drag reported by the shared sidebar primitive.
fn apply_dock_tab_drop(dock: &mut TabbedSidebarDockState, drop: SidebarTabDrop) {
    match drop {
        SidebarTabDrop::Insert {
            tab_id,
            group_id,
            index,
        } => {
            dock.move_tab_to_group(&tab_id, &group_id, Some(index));
        }
        SidebarTabDrop::SplitBefore { tab_id, group_id } => {
            if let Some(gi) = dock.groups.iter().position(|group| group.id == group_id) {
                dock.split_tab_to_new_group(&tab_id, gi);
            }
        }
        SidebarTabDrop::SplitAfter { tab_id, group_id } => {
            if let Some(gi) = dock.groups.iter().position(|group| group.id == group_id) {
                dock.split_tab_to_new_group(&tab_id, gi + 1);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Context menu request for a tab in the dynamic right dock.
#[derive(Debug, Clone)]
pub struct DockTabMenuState {
    pub tab_id: String,
    pub anchor: egui::Pos2,
}

#[allow(clippy::too_many_arguments)]
pub fn render_right_panels(
    ui: &mut Ui,
    state: &EditorState,
    prefs: &mut EditorUiPrefs,
    layers_ui: &mut LayersPanelUiState<'_>,
    paste_opts: &mut Option<PasteOptionsState>,
    selection_opts: &mut SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    fill_opts: &mut FillToolOptions,
    gradient_opts: &mut GradientToolOptions,
    gradient_draft: &Option<GradientDraftState>,
    liquify_opts: &mut LiquifyToolOptions,
    crop_tool: &mut CropToolState,
    shape_opts: &mut ShapeToolOptions,
    pen_draft: &PenDraftState,
    text_opts: &mut TextToolOptions,
    align_opts: &mut AlignToolOptions,
    object_opts: &mut ObjectSelectOptions,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    plugin_bridge: &mut fw_shell::plugin::AppPluginBridge,
    dock_tab_menu: &mut Option<DockTabMenuState>,
    dock_add_menu: &mut Option<(String, egui::Pos2)>,
    default_width: f32,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    zoom: f32,
    semantics: &mut SemanticCollector,
) -> (Option<f32>, Vec<EditorUiIntent>) {
    let mut intents = Vec::new();
    let plugin_panel_meta: Vec<(String, String)> = plugin_bridge
        .ensure_discovered(false)
        .panels
        .iter()
        .map(|p| (p.unique_id.clone(), p.spec.title.clone()))
        .collect();
    let all_panel_ids: Vec<&str> = RIGHT_DOCK_PANEL_IDS
        .iter()
        .copied()
        .chain(plugin_panel_meta.iter().map(|(id, _)| id.as_str()))
        .collect();
    let tool_tab_label = if let Some(sess) = transform_session.as_ref() {
        if sess.target == editor_protocol::TransformTargetKind::SelectionOnly {
            format!("{} (Selection)", sess.mode.label())
        } else {
            sess.mode.label().to_owned()
        }
    } else if state.active_tool == EditorTool::Move {
        "Align / Distribute".to_owned()
    } else if state.active_tool == EditorTool::Shape {
        format!("{} Options", shape_opts.kind.label())
    } else {
        format!("{} Options", state.active_tool.short_name())
    };
    let tab_label = |id: &str| -> String {
        match id {
            "tool_options" => tool_tab_label.clone(),
            "properties" => "Properties".to_owned(),
            "align" => "Align".to_owned(),
            "color" => "Color".to_owned(),
            "adjustments" => "Adjustments".to_owned(),
            "history" => "History".to_owned(),
            "layers" => "Layers".to_owned(),
            other => plugin_panel_meta
                .iter()
                .find(|(uid, _)| uid == other)
                .map(|(_, title)| title.clone())
                .unwrap_or_else(|| other.to_owned()),
        }
    };

    let mut dock = std::mem::take(&mut prefs.right_dock_groups);
    dock.sanitize();
    if dock.groups.is_empty() {
        // Never strand the dock with no `+` affordance: restore the default workspace.
        dock = TabbedSidebarDockState::new(&[
            &["tool_options", "properties", "history"][..],
            &["layers", "align"][..],
        ]);
    }

    let has_closed_tabs = !dock.closed_tabs(&all_panel_ids).is_empty();

    let docked_indices: Vec<usize> = dock
        .groups
        .iter()
        .enumerate()
        .filter(|(_, g)| !dock.is_floating(&g.id))
        .map(|(i, _)| i)
        .collect();

    let docked_w = if !docked_indices.is_empty() {
        let panel_resp = sidebar_container_side_styled(
            ui,
            "editor_right_sidebar",
            SidebarSide::Right,
            SidebarDockStyle::Seamless,
            top_inset_pt,
            bottom_inset_pt,
            default_width,
            268.0..=560.0,
            |ui| {
                let dock_h = ui.available_height().max(180.0);
                let collapsed_count = docked_indices
                    .iter()
                    .filter(|&&i| dock.is_collapsed(&dock.groups[i].id))
                    .count();
                let expanded_count = docked_indices.len().saturating_sub(collapsed_count).max(1);
                let body_total =
                    (dock_h - collapsed_count as f32 * MIN_SIDEBAR_PANEL_HEIGHT).max(160.0);
                let share = body_total / expanded_count as f32;
                let mut allocated = 0.0_f32;
                let mut expanded_left = expanded_count;
                let mut prev_seam: Option<(String, f32, egui::Rangef)> = None;
                let mut pending_moves: Vec<(String, isize)> = Vec::new();
                let mut pending_pin: Option<(String, bool)> = None;
                let mut pending_float: Option<String> = None;
                let mut pending_close: Option<String> = None;
                let mut pending_drop: Option<SidebarTabDrop> = None;

                for (pos, &gi) in docked_indices.iter().enumerate() {
                    let gid = dock.groups[gi].id.clone();
                    if let Some((prev_gid, seam_y, x_range)) = prev_seam.take() {
                        let (dy, reset) = sidebar_seamless_splitter(
                            ui,
                            &format!("right_{prev_gid}__{gid}"),
                            seam_y,
                            x_range,
                        );
                        if reset {
                            dock.clear_split_height(&prev_gid);
                        } else if dy.abs() > 0.25 {
                            let base_h = dock.split_height(&prev_gid).unwrap_or(share);
                            let min_h = MIN_SIDEBAR_PANEL_HEIGHT + 24.0;
                            let max_h = (body_total - min_h).max(min_h);
                            dock.set_split_height(&prev_gid, (base_h + dy).clamp(min_h, max_h));
                        }
                    }

                    let collapsed = dock.is_collapsed(&gid);
                    let pinned = dock.is_pinned(&gid);
                    let panel_h = if collapsed {
                        None
                    } else {
                        expanded_left = expanded_left.saturating_sub(1);
                        let min_h = MIN_SIDEBAR_PANEL_HEIGHT + 24.0;
                        let h = if expanded_left == 0 {
                            (body_total - allocated).max(min_h)
                        } else {
                            let want = dock.split_height(&gid).unwrap_or(share);
                            let reserve = expanded_left as f32 * 72.0;
                            want.clamp(min_h, (body_total - allocated - reserve).max(min_h))
                        };
                        allocated += h;
                        Some(h)
                    };

                    let tab_ids = dock.groups[gi].tabs.clone();
                    let labels: Vec<String> = tab_ids.iter().map(|id| tab_label(id)).collect();
                    let tabs: Vec<SidebarPanelTab<'_>> = tab_ids
                        .iter()
                        .enumerate()
                        .map(|(i, id)| SidebarPanelTab {
                            id,
                            label: &labels[i],
                        })
                        .collect();
                    let mut active_tab = dock.groups[gi].active_tab;
                    let mut group_collapsed = collapsed;
                    let spec = SidebarPanelSpec {
                        id: &gid,
                        title: &gid,
                        tabs: &tabs,
                        has_options: has_closed_tabs,
                        options_text: Some("+"),
                        options_tooltip: Some("Add tab"),
                        pinned,
                        allow_floating: true,
                        floating: false,
                        chrome: PanelChrome::Seamless,
                        min_height_pt: panel_h,
                        max_height_pt: panel_h,
                        ..Default::default()
                    };
                    let out: SidebarPanelOutcome = sidebar_panel_tabbed(
                        ui,
                        spec,
                        &mut active_tab,
                        &mut group_collapsed,
                        pos > 0,
                        pos + 1 < docked_indices.len(),
                        |ui, tab_idx| {
                            let Some(tab_id) = tab_ids.get(tab_idx) else {
                                return;
                            };
                            render_dock_tab_body(
                                ui,
                                tab_id,
                                state,
                                layers_ui,
                                zoom,
                                paste_opts,
                                selection_opts,
                                paint_opts,
                                fill_opts,
                                gradient_opts,
                                gradient_draft,
                                liquify_opts,
                                crop_tool,
                                shape_opts,
                                pen_draft,
                                text_opts,
                                align_opts,
                                object_opts,
                                transform_session,
                                vector_canvas,
                                plugin_bridge,
                                &mut intents,
                                semantics,
                            );
                        },
                    );
                    dock.groups[gi].active_tab = out.active_tab;
                    dock.set_collapsed(&gid, group_collapsed);
                    for (i, rect) in out.tab_rects.iter().enumerate() {
                        if let Some(tab_id) = tab_ids.get(i) {
                            push_semantic(
                                semantics,
                                format!("dock-tab-{tab_id}"),
                                "tab",
                                tab_label(tab_id),
                                *rect,
                                out.active_tab == i,
                            );
                        }
                    }
                    push_semantic(
                        semantics,
                        format!("panel-{gid}"),
                        "panel",
                        &gid,
                        out.response.rect,
                        false,
                    );
                    if let (Some(idx), Some(anchor)) =
                        (out.tab_secondary_clicked, out.tab_secondary_pos)
                        && let Some(tab_id) = tab_ids.get(idx)
                    {
                        *dock_tab_menu = Some(DockTabMenuState {
                            tab_id: tab_id.clone(),
                            anchor,
                        });
                    }
                    if out.options_clicked {
                        *dock_add_menu = Some((
                            gid.clone(),
                            out.options_anchor.unwrap_or(out.response.rect.left_top()),
                        ));
                    }
                    if out.close_clicked
                        && let Some(tab_id) = tab_ids.get(out.active_tab)
                    {
                        pending_close = Some(tab_id.clone());
                    }
                    if out.pin_clicked {
                        pending_pin = Some((gid.clone(), !pinned));
                    }
                    if out.float_toggle_clicked {
                        pending_float = Some(gid.clone());
                    }
                    if out.move_delta != 0 {
                        pending_moves.push((gid.clone(), out.move_delta));
                    }
                    if let Some(drop) = out.tab_drop {
                        pending_drop = Some(drop);
                    }
                    prev_seam =
                        Some((gid, out.response.rect.bottom(), out.response.rect.x_range()));
                }

                if let Some((gid, delta)) = pending_moves.into_iter().next() {
                    dock.move_group_step(&gid, delta);
                }
                if let Some((gid, next_pin)) = pending_pin {
                    dock.set_pinned(&gid, next_pin);
                }
                if let Some(gid) = pending_float {
                    dock.set_floating(&gid, true);
                }
                if let Some(tab_id) = pending_close {
                    dock.close_tab(&tab_id);
                }
                if let Some(drop) = pending_drop {
                    apply_dock_tab_drop(&mut dock, drop);
                }
            },
        );
        Some(panel_resp.rect.width())
    } else {
        None
    };

    let floating_indices: Vec<usize> = dock
        .groups
        .iter()
        .enumerate()
        .filter(|(i, g)| dock.is_floating(&g.id) && !docked_indices.contains(i))
        .map(|(i, _)| i)
        .collect();
    if !floating_indices.is_empty() {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let constrain = Rect::from_min_max(
            egui::pos2(screen.left() + 8.0, screen.top() + top_inset_pt + 8.0),
            egui::pos2(
                screen.right() - 8.0,
                screen.bottom() - bottom_inset_pt - 8.0,
            ),
        );
        for (n, gi) in floating_indices.iter().enumerate() {
            let gid = dock.groups[*gi].id.clone();
            let tab_ids = dock.groups[*gi].tabs.clone();
            let labels: Vec<String> = tab_ids.iter().map(|id| tab_label(id)).collect();
            let tabs: Vec<SidebarPanelTab<'_>> = tab_ids
                .iter()
                .enumerate()
                .map(|(i, id)| SidebarPanelTab {
                    id,
                    label: &labels[i],
                })
                .collect();
            let mut active_tab = dock.groups[*gi].active_tab;
            let mut collapsed = dock.is_collapsed(&gid);
            let pinned = dock.is_pinned(&gid);
            let spec = SidebarPanelSpec {
                id: &gid,
                title: &gid,
                tabs: &tabs,
                has_options: has_closed_tabs,
                options_text: Some("+"),
                options_tooltip: Some("Add tab"),
                pinned,
                allow_floating: true,
                floating: true,
                chrome: PanelChrome::Card,
                ..Default::default()
            };
            let placement = FloatingPanelPlacement {
                default_pos: egui::pos2(
                    (constrain.right() - 310.0 - n as f32 * 18.0).max(constrain.left()),
                    constrain.top() + 12.0 + n as f32 * 28.0,
                ),
                default_width: 296.0,
                min_width: 220.0,
                max_height: (constrain.height() - 24.0).max(200.0),
                constrain_rect: constrain,
            };
            let mut saved = dock.floating_rect(&gid);
            let out = floating_panel_tabbed(
                &ctx,
                spec,
                &mut active_tab,
                placement,
                saved.as_mut(),
                &mut collapsed,
                |ui, tab_idx| {
                    let Some(tab_id) = tab_ids.get(tab_idx) else {
                        return;
                    };
                    render_dock_tab_body(
                        ui,
                        tab_id,
                        state,
                        layers_ui,
                        zoom,
                        paste_opts,
                        selection_opts,
                        paint_opts,
                        fill_opts,
                        gradient_opts,
                        gradient_draft,
                        liquify_opts,
                        crop_tool,
                        shape_opts,
                        pen_draft,
                        text_opts,
                        align_opts,
                        object_opts,
                        transform_session,
                        vector_canvas,
                        plugin_bridge,
                        &mut intents,
                        semantics,
                    );
                },
            );
            dock.groups[*gi].active_tab = out.active_tab;
            dock.set_collapsed(&gid, collapsed);
            if let Some(r) = saved {
                dock.set_floating_rect(&gid, r);
            }
            if out.float_toggle_clicked {
                dock.set_floating(&gid, false);
            }
            if out.options_clicked {
                *dock_add_menu = Some((
                    gid.clone(),
                    out.options_anchor.unwrap_or(out.response.rect.left_top()),
                ));
            }
            if let Some(drop) = out.tab_drop {
                apply_dock_tab_drop(&mut dock, drop);
            }
            if let (Some(idx), Some(anchor)) = (out.tab_secondary_clicked, out.tab_secondary_pos)
                && let Some(tab_id) = tab_ids.get(idx)
            {
                *dock_tab_menu = Some(DockTabMenuState {
                    tab_id: tab_id.clone(),
                    anchor,
                });
            }
            if out.close_clicked
                && let Some(tab_id) = tab_ids.get(out.active_tab)
            {
                dock.close_tab(tab_id);
            }
        }
    }

    // Add-tab popover (`+` in a group header).
    if let Some((group_id, anchor)) = dock_add_menu.take() {
        let closed = dock.closed_tabs(&all_panel_ids);
        if !closed.is_empty() {
            let labelled: Vec<(String, String)> = closed
                .iter()
                .map(|id| ((*id).to_owned(), tab_label(id)))
                .collect();
            let entries: Vec<PopupMenuEntry<'_>> = labelled
                .iter()
                .map(|(id, label)| {
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: id.as_str(),
                        label: label.as_str(),
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: false,
                    })
                })
                .collect();
            let mut open = true;
            let out = popup_menu_with_options(
                ui.ctx(),
                "editor_dock_add_tab",
                anchor,
                &entries,
                &mut open,
                PopupMenuOptions {
                    trailing_check: false,
                    stay_open_ids: &[],
                    ..Default::default()
                },
            );
            if let Some(id) = out.clicked_id {
                dock.open_tab(&id, Some(&group_id));
            } else if open {
                *dock_add_menu = Some((group_id, anchor));
            }
        }
    }

    // Tab context menu (precise alternative to drag-and-drop).
    if let Some(menu) = dock_tab_menu.take()
        && let Some(gi) = dock.group_of(&menu.tab_id)
    {
        let gid = dock.groups[gi].id.clone();
        let is_floating = dock.is_floating(&gid);
        let prev_docked_gid = if is_floating {
            None
        } else {
            (0..gi)
                .rev()
                .find(|&idx| !dock.is_floating(&dock.groups[idx].id))
                .map(|idx| dock.groups[idx].id.clone())
        };
        let next_docked_gid = if is_floating {
            None
        } else {
            ((gi + 1)..dock.groups.len())
                .find(|&idx| !dock.is_floating(&dock.groups[idx].id))
                .map(|idx| dock.groups[idx].id.clone())
        };
        let ti = dock.groups[gi]
            .tabs
            .iter()
            .position(|t| t == &menu.tab_id)
            .unwrap_or(0);
        let entries = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-left",
                label: "Move Left",
                shortcut: "",
                icon: None,
                enabled: ti > 0,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-right",
                label: "Move Right",
                shortcut: "",
                icon: None,
                enabled: ti + 1 < dock.groups[gi].tabs.len(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-group-up",
                label: "Move Up",
                shortcut: "",
                icon: None,
                enabled: prev_docked_gid.is_some(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-group-down",
                label: "Move Down",
                shortcut: "",
                icon: None,
                enabled: next_docked_gid.is_some(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-split-above",
                label: "Split to New Group Above",
                shortcut: "",
                icon: None,
                enabled: dock.groups[gi].tabs.len() >= 2,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-split-below",
                label: "Split to New Group Below",
                shortcut: "",
                icon: None,
                enabled: dock.groups[gi].tabs.len() >= 2,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-float",
                label: "Float Tab",
                shortcut: "",
                icon: Some(Icon::FloatPanel),
                enabled: true,
                danger: false,
                active: dock.is_floating(&gid),
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-close",
                label: "Close Tab",
                shortcut: "",
                icon: Some(Icon::Close),
                enabled: true,
                danger: true,
                active: false,
            }),
        ];
        let mut open = true;
        let out = popup_menu_with_options(
            ui.ctx(),
            "editor_dock_tab_context",
            menu.anchor,
            &entries,
            &mut open,
            PopupMenuOptions {
                trailing_check: true,
                stay_open_ids: &[],
                ..Default::default()
            },
        );
        match out.clicked_id.as_deref() {
            Some("tab-left") => {
                dock.reorder_tab_in_group(&gid, ti, ti.saturating_sub(1));
            }
            Some("tab-right") => {
                dock.reorder_tab_in_group(&gid, ti, (ti + 1).min(dock.groups[gi].tabs.len() - 1));
            }
            Some("tab-group-up") => {
                if let Some(target) = prev_docked_gid {
                    dock.move_tab_to_group(&menu.tab_id, &target, None);
                }
            }
            Some("tab-group-down") => {
                if let Some(target) = next_docked_gid {
                    dock.move_tab_to_group(&menu.tab_id, &target, None);
                }
            }
            Some("tab-split-above") => {
                dock.split_tab_to_new_group(&menu.tab_id, gi);
            }
            Some("tab-split-below") => {
                dock.split_tab_to_new_group(&menu.tab_id, gi + 1);
            }
            Some("tab-float") => {
                float_tab_in_dock(&mut dock, &menu.tab_id);
            }
            Some("tab-close") => {
                dock.close_tab(&menu.tab_id);
            }
            None if open => *dock_tab_menu = Some(menu),
            _ => {}
        }
    }

    dock.sanitize();
    prefs.right_dock_groups = dock;
    prefs.sync_legacy_panel_flags();
    (docked_w, intents)
}

#[allow(clippy::too_many_arguments)]
fn render_dock_tab_body(
    ui: &mut Ui,
    tab_id: &str,
    state: &EditorState,
    layers_ui: &mut LayersPanelUiState<'_>,
    zoom: f32,
    paste_opts: &mut Option<PasteOptionsState>,
    selection_opts: &mut SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    fill_opts: &mut FillToolOptions,
    gradient_opts: &mut GradientToolOptions,
    gradient_draft: &Option<GradientDraftState>,
    liquify_opts: &mut LiquifyToolOptions,
    crop_tool: &mut CropToolState,
    shape_opts: &mut ShapeToolOptions,
    pen_draft: &PenDraftState,
    text_opts: &mut TextToolOptions,
    align_opts: &mut AlignToolOptions,
    object_opts: &mut ObjectSelectOptions,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    plugin_bridge: &mut fw_shell::plugin::AppPluginBridge,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    match tab_id {
        "tool_options" => render_tool_options_body(
            ui,
            state,
            zoom,
            layers_ui.doc_store,
            paste_opts,
            selection_opts,
            paint_opts,
            fill_opts,
            gradient_opts,
            gradient_draft,
            liquify_opts,
            crop_tool,
            shape_opts,
            pen_draft,
            text_opts,
            align_opts,
            object_opts,
            transform_session,
            vector_canvas,
            intents,
            semantics,
        ),
        "properties" => {
            render_properties_inspector(ui, state, layers_ui.doc_store, vector_canvas, intents);
            sidebar_spring(ui);
        }
        "align" => {
            render_align_panel(
                ui,
                state,
                layers_ui.doc_store,
                align_opts,
                object_opts,
                vector_canvas,
                intents,
                semantics,
            );
            sidebar_spring(ui);
        }
        "color" => {
            render_color_panel(ui, state, intents);
            sidebar_spring(ui);
        }
        "adjustments" => {
            render_adjustments_panel(ui, state, intents);
            sidebar_spring(ui);
        }
        "history" => render_history_body(ui, state, intents, semantics),
        "layers" => render_layers_body(ui, state, layers_ui, vector_canvas, intents, semantics),
        other => {
            render_plugin_dock_panel(ui, other, state, plugin_bridge, intents, semantics);
        }
    }
}

/// Body of the context-sensitive Tool Options tab in the right sidebar.
#[allow(clippy::too_many_arguments)]
fn render_tool_options_body(
    ui: &mut Ui,
    state: &EditorState,
    zoom: f32,
    doc_store: &SharedDocumentStore,
    paste_opts: &mut Option<PasteOptionsState>,
    selection_opts: &mut SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    fill_opts: &mut FillToolOptions,
    gradient_opts: &mut GradientToolOptions,
    gradient_draft: &Option<GradientDraftState>,
    liquify_opts: &mut LiquifyToolOptions,
    crop_tool: &mut CropToolState,
    shape_opts: &mut ShapeToolOptions,
    pen_draft: &PenDraftState,
    text_opts: &mut TextToolOptions,
    align_opts: &mut AlignToolOptions,
    object_opts: &mut ObjectSelectOptions,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    ui.spacing_mut().item_spacing.y = 6.0;

    if let Some(sess) = transform_session.as_mut() {
        render_transform_options(ui, sess, intents, semantics);
        sidebar_spring(ui);
        return;
    }

    // Quick edit button when active layer is a non-destructive Adjustment Layer.
    if let Some(doc) = state.active_document()
        && let Some(aid) = doc.active_layer_id
        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
        && layer.kind == LayerKind::Adjustment
    {
        let adj_label = layer.adjustment_label.as_deref().unwrap_or("Adjustment");
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Adjustment: {adj_label}"))
                    .size(DesignTokens::TEXT_CAPTION)
                    .strong()
                    .color(pal.text_primary),
            );
            if ui
                .add_enabled(!layer.locked, egui::Button::new("Edit…"))
                .clicked()
            {
                intents.push(EditorUiIntent::OpenEditAdjustmentLayerDialog(layer.id));
            }
        });
        ui.separator();
    }

    if let Some(po) = paste_opts.as_ref() {
        let valid = state
            .active_document()
            .is_some_and(|d| d.id == po.doc_id && d.layers.iter().any(|l| l.id == po.layer_id));
        if !valid {
            *paste_opts = None;
        }
    }

    if let (Some(po), Some(doc)) = (paste_opts.clone(), state.active_document()) {
        let layer_opt = doc.layers.iter().find(|l| l.id == po.layer_id);
        let layer_locked = layer_opt.is_some_and(|l| l.locked);
        let (cur_w, cur_h) = layer_opt
            .and_then(|l| l.bounds_px)
            .map(|[x0, y0, x1, y1]| ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32))
            .unwrap_or((po.width, po.height));
        let can_expand = cur_w > doc.width || cur_h > doc.height;

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Paste Options")
                    .strong()
                    .size(DesignTokens::TEXT_BODY)
                    .color(pal.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toolbar_icon_button(ui, Icon::Close, false, true, "Dismiss paste options", 18.0)
                    .clicked()
                {
                    intents.push(EditorUiIntent::DismissPasteOptions);
                }
            });
        });
        let src_suffix = po
            .source_label
            .as_deref()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default();
        ui.label(
            egui::RichText::new(format!(
                "{} · {} × {} px{src_suffix}",
                po.layer_name, cur_w, cur_h
            ))
            .size(DesignTokens::TEXT_CAPTION)
            .color(pal.text_secondary),
        );
        let gap = 6.0;
        let avail_w = ui.available_width();
        let col_w = ((avail_w - gap) * 0.5).max(72.0);
        let btn_size = Vec2::new(col_w, DesignTokens::CONTROL_HEIGHT);

        // Symmetrical 2-column × 3-row grid, flush on both left and right edges
        egui::Grid::new("paste_options_grid")
            .num_columns(2)
            .spacing(Vec2::new(gap, 4.0))
            .show(ui, |ui| {
                // Row 1: Position
                let center_resp = ui.add_enabled(
                    !layer_locked,
                    egui::Button::new("Center").min_size(btn_size),
                );
                push_semantic(
                    semantics,
                    "btn-paste-center",
                    "button",
                    "Center",
                    center_resp.rect,
                    false,
                );
                if center_resp.clicked() {
                    intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                        layer_id: po.layer_id,
                        offset_x: (doc.width as i32 - cur_w as i32) / 2,
                        offset_y: (doc.height as i32 - cur_h as i32) / 2,
                        gesture_id: None,
                    }));
                }
                let origin_resp = ui.add_enabled(
                    !layer_locked,
                    egui::Button::new("Origin (0, 0)").min_size(btn_size),
                );
                push_semantic(
                    semantics,
                    "btn-paste-origin",
                    "button",
                    "Origin (0, 0)",
                    origin_resp.rect,
                    false,
                );
                if origin_resp.clicked() {
                    intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                        layer_id: po.layer_id,
                        offset_x: 0,
                        offset_y: 0,
                        gesture_id: None,
                    }));
                }
                ui.end_row();

                // Row 2: Sizing
                let fit_resp = ui.add_enabled(
                    !layer_locked,
                    egui::Button::new("Fit to Canvas").min_size(btn_size),
                );
                push_semantic(
                    semantics,
                    "btn-paste-fit-canvas",
                    "button",
                    "Fit to Canvas",
                    fit_resp.rect,
                    false,
                );
                if fit_resp.clicked() {
                    intents.push(EditorUiIntent::Command(EditorCommand::FitLayerToCanvas {
                        layer_id: po.layer_id,
                    }));
                }
                let expand_resp = ui.add_enabled(
                    can_expand,
                    egui::Button::new("Expand Canvas").min_size(btn_size),
                );
                push_semantic(
                    semantics,
                    "btn-paste-expand-canvas",
                    "button",
                    "Expand Canvas",
                    expand_resp.rect,
                    false,
                );
                if expand_resp.clicked() {
                    intents.push(EditorUiIntent::ExpandCanvasToFitLayer {
                        layer_id: po.layer_id,
                    });
                }
                ui.end_row();

                // Row 3: Document / Tool
                if ui
                    .add(egui::Button::new("New Document").min_size(btn_size))
                    .clicked()
                {
                    intents.push(EditorUiIntent::NewDocumentFromClipboardRequested);
                }
                if let Some([cx, cy]) = po.paste_cursor_offset {
                    if ui
                        .add_enabled(
                            !layer_locked,
                            egui::Button::new("At Cursor").min_size(btn_size),
                        )
                        .clicked()
                    {
                        intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                            layer_id: po.layer_id,
                            offset_x: cx - (cur_w as i32) / 2,
                            offset_y: cy - (cur_h as i32) / 2,
                            gesture_id: None,
                        }));
                    }
                } else if ui
                    .add_enabled(
                        state.active_tool != EditorTool::Move,
                        egui::Button::new("Move Tool").min_size(btn_size),
                    )
                    .clicked()
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                        tool: EditorTool::Move,
                    }));
                }
                ui.end_row();
            });
        ui.separator();
    }

    match state.active_tool {
        EditorTool::Move => {
            render_move_align_options(ui, state, align_opts, intents);
        }
        EditorTool::Hand => {
            ui.label(
                egui::RichText::new("Drag canvas to pan")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );
            ui.label(
                egui::RichText::new("Spacebar = temporary hand")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
            ui.horizontal(|ui| {
                if ui.button("Fit").clicked() {
                    intents.push(EditorUiIntent::ZoomFit);
                }
                if ui.button("100%").clicked() {
                    intents.push(EditorUiIntent::ZoomActualSize);
                }
            });
        }
        EditorTool::Zoom => {
            ui.label(
                egui::RichText::new(format!("Scale: {:.0}%", zoom * 100.0))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );
            ui.horizontal(|ui| {
                if ui.button("-").clicked() {
                    intents.push(EditorUiIntent::ZoomOut);
                }
                if ui.button("+").clicked() {
                    intents.push(EditorUiIntent::ZoomIn);
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Fit").clicked() {
                    intents.push(EditorUiIntent::ZoomFit);
                }
                if ui.button("100%").clicked() {
                    intents.push(EditorUiIntent::ZoomActualSize);
                }
            });
        }
        EditorTool::SelectRect
        | EditorTool::SelectEllipse
        | EditorTool::SelectLasso
        | EditorTool::SelectPolyLasso
        | EditorTool::SelectMagneticLasso
        | EditorTool::SelectMagicWand => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let modes = [
                    (
                        SelectionMode::Replace,
                        "sel-mode-replace",
                        "New",
                        "New selection",
                    ),
                    (
                        SelectionMode::Add,
                        "sel-mode-add",
                        "Add",
                        "Add to selection (Shift)",
                    ),
                    (
                        SelectionMode::Subtract,
                        "sel-mode-subtract",
                        "Sub",
                        "Subtract from selection (Alt)",
                    ),
                    (
                        SelectionMode::Intersect,
                        "sel-mode-intersect",
                        "Int",
                        "Intersect with selection (Shift+Alt)",
                    ),
                ];
                let btn_w = ((ui.available_width() - 12.0) / 4.0).max(32.0);
                for (mode, sem_id, label, tip) in modes {
                    let selected = selection_opts.mode == mode;
                    let fill = if selected {
                        pal.bg_selected
                    } else {
                        pal.bg_elevated
                    };
                    let stroke_col = if selected { pal.accent } else { pal.border };
                    let text_col = if selected {
                        pal.accent
                    } else {
                        pal.text_secondary
                    };
                    let resp = ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(label)
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(text_col),
                            )
                            .fill(fill)
                            .stroke(Stroke::new(1.0, stroke_col))
                            .min_size(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT)),
                        )
                        .on_hover_text(tip);
                    push_semantic(semantics, sem_id, "button", label, resp.rect, selected);
                    if resp.clicked() {
                        selection_opts.mode = mode;
                    }
                }
            });

            let mut feather = selection_opts.feather_px;
            let f_out = labeled_scrubber(
                ui,
                &mut feather,
                &ScrubberSpec {
                    id_salt: "editor_sel_feather",
                    label: "Feather",
                    min: 0.0,
                    max: 100.0,
                    default_value: 0.0,
                    step: 0.5,
                    decimals: 1,
                    suffix: " px",
                },
            );
            if f_out.changed() {
                selection_opts.feather_px = feather.clamp(0.0, 100.0);
            }

            if state.active_tool == EditorTool::SelectMagicWand {
                let mut tol = f32::from(selection_opts.wand_tolerance);
                let t_out = labeled_scrubber(
                    ui,
                    &mut tol,
                    &ScrubberSpec {
                        id_salt: "editor_wand_tolerance",
                        label: "Tolerance",
                        min: 0.0,
                        max: 255.0,
                        default_value: 32.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
                if t_out.changed() {
                    selection_opts.wand_tolerance = tol.round().clamp(0.0, 255.0) as u8;
                }

                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Contiguous")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = toggle_switch(ui, &mut selection_opts.wand_contiguous);
                        push_semantic(
                            semantics,
                            "sel-opt-contiguous",
                            "switch",
                            "Contiguous",
                            resp.rect,
                            selection_opts.wand_contiguous,
                        );
                    });
                });
            }

            if state.active_tool == EditorTool::SelectMagneticLasso {
                let mut width = selection_opts.magnetic_width_px as f32;
                let w_out = labeled_scrubber(
                    ui,
                    &mut width,
                    &ScrubberSpec {
                        id_salt: "editor_mag_width",
                        label: "Width",
                        min: 1.0,
                        max: 40.0,
                        default_value: 10.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: " px",
                    },
                );
                if w_out.changed() {
                    selection_opts.magnetic_width_px = width.round().clamp(1.0, 40.0) as u32;
                }

                let mut contrast = f32::from(selection_opts.magnetic_contrast_pct);
                let c_out = labeled_scrubber(
                    ui,
                    &mut contrast,
                    &ScrubberSpec {
                        id_salt: "editor_mag_contrast",
                        label: "Contrast",
                        min: 1.0,
                        max: 100.0,
                        default_value: 10.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "%",
                    },
                );
                if c_out.changed() {
                    selection_opts.magnetic_contrast_pct = contrast.round().clamp(1.0, 100.0) as u8;
                }

                let mut freq = f32::from(selection_opts.magnetic_frequency);
                let fr_out = labeled_scrubber(
                    ui,
                    &mut freq,
                    &ScrubberSpec {
                        id_salt: "editor_mag_frequency",
                        label: "Frequency",
                        min: 0.0,
                        max: 100.0,
                        default_value: 57.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
                if fr_out.changed() {
                    selection_opts.magnetic_frequency = freq.round().clamp(0.0, 100.0) as u8;
                }
            }

            if matches!(
                state.active_tool,
                EditorTool::SelectMagicWand | EditorTool::SelectMagneticLasso
            ) {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Sample All Layers")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = toggle_switch(ui, &mut selection_opts.sample_all_layers);
                        push_semantic(
                            semantics,
                            "sel-opt-sample-all",
                            "switch",
                            "Sample All Layers",
                            resp.rect,
                            selection_opts.sample_all_layers,
                        );
                    });
                });
            }

            if state.active_tool != EditorTool::SelectRect {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Anti-alias")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = toggle_switch(ui, &mut selection_opts.anti_alias);
                        push_semantic(
                            semantics,
                            "sel-opt-antialias",
                            "switch",
                            "Anti-alias",
                            resp.rect,
                            selection_opts.anti_alias,
                        );
                    });
                });
            }

            if let Some(sel) = state.active_document().and_then(|d| d.selection) {
                let w = (sel.bounds_px[2] - sel.bounds_px[0]).max(0);
                let h = (sel.bounds_px[3] - sel.bounds_px[1]).max(0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{w} × {h} px"))
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Deselect").clicked() {
                            intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
                        }
                    });
                });
            }
        }
        EditorTool::Brush | EditorTool::Eraser => {
            let is_eraser = state.active_tool == EditorTool::Eraser;
            let opts = if is_eraser {
                &mut paint_opts.eraser
            } else {
                &mut paint_opts.brush
            };
            let mut size = opts.size_px;
            let s_out = labeled_scrubber(
                ui,
                &mut size,
                &ScrubberSpec {
                    id_salt: if is_eraser {
                        "editor_eraser_size"
                    } else {
                        "editor_brush_size"
                    },
                    label: "Size",
                    min: 1.0,
                    max: 2000.0,
                    default_value: if is_eraser { 32.0 } else { 24.0 },
                    step: 1.0,
                    decimals: 0,
                    suffix: " px",
                },
            );
            if s_out.changed() {
                opts.size_px = size.clamp(1.0, 2000.0);
            }

            let mut hardness_pct = (opts.hardness * 100.0).round();
            let h_out = labeled_scrubber(
                ui,
                &mut hardness_pct,
                &ScrubberSpec {
                    id_salt: if is_eraser {
                        "editor_eraser_hardness"
                    } else {
                        "editor_brush_hardness"
                    },
                    label: "Hardness",
                    min: 0.0,
                    max: 100.0,
                    default_value: 80.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "%",
                },
            );
            if h_out.changed() {
                opts.hardness = (hardness_pct / 100.0).clamp(0.0, 1.0);
            }

            let mut opacity_pct = (opts.opacity * 100.0).round();
            let o_out = labeled_scrubber(
                ui,
                &mut opacity_pct,
                &ScrubberSpec {
                    id_salt: if is_eraser {
                        "editor_eraser_opacity"
                    } else {
                        "editor_brush_opacity"
                    },
                    label: "Opacity",
                    min: 0.0,
                    max: 100.0,
                    default_value: 100.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "%",
                },
            );
            if o_out.changed() {
                opts.opacity = (opacity_pct / 100.0).clamp(0.0, 1.0);
            }

            let mut flow_pct = (opts.flow * 100.0).round();
            let fl_out = labeled_scrubber(
                ui,
                &mut flow_pct,
                &ScrubberSpec {
                    id_salt: if is_eraser {
                        "editor_eraser_flow"
                    } else {
                        "editor_brush_flow"
                    },
                    label: "Flow",
                    min: 1.0,
                    max: 100.0,
                    default_value: 100.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "%",
                },
            );
            if fl_out.changed() {
                opts.flow = (flow_pct / 100.0).clamp(0.01, 1.0);
            }

            let mut spacing_pct = (opts.spacing * 100.0).round();
            let sp_out = labeled_scrubber(
                ui,
                &mut spacing_pct,
                &ScrubberSpec {
                    id_salt: if is_eraser {
                        "editor_eraser_spacing"
                    } else {
                        "editor_brush_spacing"
                    },
                    label: "Spacing",
                    min: 5.0,
                    max: 200.0,
                    default_value: 15.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "%",
                },
            );
            if sp_out.changed() {
                opts.spacing = (spacing_pct / 100.0).clamp(0.05, 2.0);
            }
        }
        EditorTool::Eyedropper => {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Sample All Layers")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let resp = toggle_switch(ui, &mut paint_opts.eyedropper_sample_all);
                    push_semantic(
                        semantics,
                        "eyedropper-opt-sample-all",
                        "switch",
                        "Sample All Layers",
                        resp.rect,
                        paint_opts.eyedropper_sample_all,
                    );
                });
            });
        }
        EditorTool::Crop => {
            render_crop_options(ui, state, crop_tool, intents, semantics);
        }
        EditorTool::Shape => {
            render_shape_options(ui, shape_opts, pen_draft, intents, semantics);
        }
        EditorTool::Pen => {
            render_pen_options(ui, state, shape_opts, pen_draft, intents, semantics);
        }
        EditorTool::ObjectSelect => {
            render_object_select_options(
                ui,
                state,
                doc_store,
                object_opts,
                vector_canvas,
                intents,
                semantics,
            );
        }
        EditorTool::PathSelect => {
            render_path_select_options(ui, state, doc_store, vector_canvas, intents, semantics);
        }
        EditorTool::PaintBucket => {
            render_paint_bucket_options(ui, fill_opts);
        }
        EditorTool::Gradient => {
            render_gradient_options(ui, state, gradient_opts, gradient_draft, intents, semantics);
        }
        EditorTool::Liquify => {
            render_liquify_options(ui, liquify_opts);
        }
        EditorTool::Text => {
            render_text_options(ui, state, text_opts, intents);
        }
    }

    // Keep the tool controls top-aligned and let the blank remainder fill the docked panel.
    sidebar_spring(ui);
}

fn render_crop_options(
    ui: &mut Ui,
    state: &EditorState,
    crop_tool: &mut CropToolState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    };

    let cw = doc.width.max(1);
    let ch = doc.height.max(1);
    let has_rect = crop_tool.rect.is_some();
    let (x_val, y_val, w_val, h_val) = match crop_tool.rect {
        Some([x0, y0, x1, y1]) => (x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32),
        None => (0, 0, 0, 0),
    };

    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);

    // 1. Position X / Y (unified with Viewer `crop_xy_row`: `X / Y` [x] / [y] px)
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("X / Y")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        let max_x = if has_rect {
            (cw as i32 - w_val as i32).max(0)
        } else {
            0
        };
        let max_y = if has_rect {
            (ch as i32 - h_val as i32).max(0)
        } else {
            0
        };

        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.spacing_mut().item_spacing.x = 4.0;
                let field_w = ((ctrl_w - 36.0) * 0.5).clamp(40.0, 74.0);

                let mut cur_x = x_val;
                let rx = ui
                    .add_enabled_ui(has_rect && max_x > 0, |ui| {
                        ui.add_sized(
                            Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                            egui::DragValue::new(&mut cur_x)
                                .range(0..=max_x)
                                .speed(1.0)
                                .max_decimals(0),
                        )
                    })
                    .inner;
                semantics.push_node(
                    "crop-pos-x",
                    "spinbutton",
                    "Crop X",
                    Some(rx.rect),
                    has_rect && max_x > 0,
                    false,
                    Some(cur_x.to_string()),
                );
                if rx.changed()
                    && let Some([_, y0, _, y1]) = crop_tool.rect
                {
                    let nx0 = cur_x.clamp(0, max_x);
                    crop_tool.rect = Some([nx0, y0, nx0 + w_val as i32, y1]);
                }

                ui.label(egui::RichText::new("/").small().color(pal.text_muted));

                let mut cur_y = y_val;
                let ry = ui
                    .add_enabled_ui(has_rect && max_y > 0, |ui| {
                        ui.add_sized(
                            Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                            egui::DragValue::new(&mut cur_y)
                                .range(0..=max_y)
                                .speed(1.0)
                                .max_decimals(0),
                        )
                    })
                    .inner;
                semantics.push_node(
                    "crop-pos-y",
                    "spinbutton",
                    "Crop Y",
                    Some(ry.rect),
                    has_rect && max_y > 0,
                    false,
                    Some(cur_y.to_string()),
                );
                if ry.changed()
                    && let Some([x0, _, x1, _]) = crop_tool.rect
                {
                    let ny0 = cur_y.clamp(0, max_y);
                    crop_tool.rect = Some([x0, ny0, x1, ny0 + h_val as i32]);
                }

                ui.label(egui::RichText::new("px").small().color(pal.text_muted));
            },
        );
    });

    // 2. Unified Width / Height / Ratio 2-of-3 binder (shared L2 widget with Viewer & Manager)
    let mut size_nodes: Vec<SizeBindingNode> = Vec::new();
    let size_changed = ui
        .push_id("editor_crop_size", |ui| {
            width_height_ratio(ui, &mut crop_tool.binding, &mut size_nodes)
        })
        .inner;
    for node in size_nodes {
        semantics.push_node(
            format!("editor-crop-{}", node.id),
            node.role,
            node.label,
            Some(node.rect),
            node.enabled,
            node.selected,
            Some(node.value),
        );
    }
    if size_changed && !crop_tool.binding.blank {
        let [w, h] = crop_tool.binding.pixel_size();
        crop_tool.apply_dimensions_with_anchor(w, h, cw, ch);
    }

    // 3. Preset dropdown (unified with Viewer: Free + RATIO_PRESETS + LoRA 1024 / 768 tiers)
    let presets_1024 = lora_presets_for(1024, Some([cw, ch]));
    let presets_768 = lora_presets_for(768, Some([cw, ch]));
    let active_ratio = crop_tool.active_ratio_lock();
    let preset_label = if !has_rect && active_ratio.is_none() {
        "Free".to_owned()
    } else if let Some(r) = active_ratio {
        RATIO_PRESETS
            .iter()
            .find(|(_, pr)| (*pr - r).abs() < 1e-3)
            .map(|(lbl, _)| format!("{lbl} · {w_val}×{h_val}"))
            .unwrap_or_else(|| format!("{} · {w_val}×{h_val}", format_ratio(r)))
    } else if let Some(p) = presets_1024
        .iter()
        .chain(presets_768.iter())
        .find(|p| p.width == w_val && p.height == h_val)
    {
        format!("{} · {}×{}", p.label, p.width, p.height)
    } else if has_rect {
        format!("Custom · {w_val}×{h_val}")
    } else {
        "Free".to_owned()
    };

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Preset")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        let combo = ComboBox::from_id_salt("editor_crop_preset")
            .width(ctrl_w)
            .truncate()
            .selected_text(&preset_label)
            .show_ui(ui, |ui| {
                let is_free = active_ratio.is_none();
                if ui.selectable_label(is_free, "Free").clicked() {
                    crop_tool.apply_ratio_preset(None, cw, ch);
                }
                for (lbl, r) in RATIO_PRESETS {
                    let [pw, ph] = fit_ratio_to_grid(r, [cw, ch]);
                    let selected = active_ratio.is_some_and(|cur| (cur - r).abs() < 1e-3);
                    if ui
                        .selectable_label(selected, format!("{lbl} · {pw}×{ph}"))
                        .clicked()
                    {
                        crop_tool.apply_ratio_preset(Some(r), cw, ch);
                    }
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("LoRA 1024")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &presets_1024 {
                    let selected = p.width == w_val && p.height == h_val;
                    if ui
                        .selectable_label(
                            selected,
                            format!("{} · {}×{}", p.label, p.width, p.height),
                        )
                        .clicked()
                    {
                        crop_tool.apply_ratio_preset(None, cw, ch);
                        crop_tool.apply_dimensions_with_anchor(p.width, p.height, cw, ch);
                    }
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("LoRA 768")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &presets_768 {
                    let selected = p.width == w_val && p.height == h_val;
                    if ui
                        .selectable_label(
                            selected,
                            format!("{} · {}×{}", p.label, p.width, p.height),
                        )
                        .clicked()
                    {
                        crop_tool.apply_ratio_preset(None, cw, ch);
                        crop_tool.apply_dimensions_with_anchor(p.width, p.height, cw, ch);
                    }
                }
            });
        semantics.push_node(
            "crop-preset-combo",
            "combobox",
            "Crop Preset",
            Some(combo.response.rect),
            true,
            false,
            Some(preset_label),
        );
    });

    // 5. 3×3 Anchor Grid (pure vector Painter primitives — zero Unicode font glyphs)
    if let Some(anchor) = anchor_3x3_grid(ui, crop_tool.anchor, label_w, gap, semantics, "crop") {
        crop_tool.set_anchor_and_align(anchor, cw, ch);
    }

    // 6. Footer Actions (Apply + Reset)
    ui.separator();
    let can_apply = crop_tool.rect.is_some();
    let can_reset = crop_tool.rect.is_some() || crop_tool.binding.locks.locked_count() > 0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let btn_w = ((row_w - gap) * 0.5).max(64.0);
        let apply_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Apply",
                    Some(Icon::Check),
                    ButtonVariant::Primary,
                    can_apply,
                )
            })
            .inner;
        semantics.push_node(
            "btn-crop-apply",
            "button",
            "Apply Crop",
            Some(apply_resp.rect),
            can_apply,
            false,
            None,
        );
        if apply_resp.clicked() && can_apply {
            intents.push(EditorUiIntent::ApplyCropRequested);
        }

        let reset_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Reset",
                    Some(Icon::Refresh),
                    ButtonVariant::Secondary,
                    can_reset,
                )
            })
            .inner;
        semantics.push_node(
            "btn-crop-reset",
            "button",
            "Reset Crop",
            Some(reset_resp.rect),
            can_reset,
            false,
            None,
        );
        if reset_resp.clicked() && can_reset {
            intents.push(EditorUiIntent::ResetCropRequested);
        }
    });
}

fn render_transform_move_rows(ui: &mut Ui, sess: &mut TransformSession, row_w: f32, gap: f32) {
    let pal = active_palette(ui.ctx());
    let label_w = 52.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);
    let q = sess.current_quad();
    let mut cur_x = q.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min).round() as i32;
    let mut cur_y = q.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min).round() as i32;
    let prev_x = cur_x;
    let prev_y = cur_y;

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("X / Y")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.spacing_mut().item_spacing.x = 4.0;
                let field_w = ((ctrl_w - 36.0) * 0.5).clamp(40.0, 74.0);

                let rx = ui.add_sized(
                    Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut cur_x)
                        .range(-16384..=16384)
                        .speed(1.0)
                        .max_decimals(0),
                );
                ui.label(egui::RichText::new("/").small().color(pal.text_muted));
                let ry = ui.add_sized(
                    Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut cur_y)
                        .range(-16384..=16384)
                        .speed(1.0)
                        .max_decimals(0),
                );
                ui.label(egui::RichText::new("px").small().color(pal.text_muted));

                if rx.changed() || ry.changed() {
                    let dx = f64::from(cur_x - prev_x);
                    let dy = f64::from(cur_y - prev_y);
                    sess.translate[0] += dx;
                    sess.translate[1] += dy;
                    sess.sync_quad_from_affine();
                }
            },
        );
    });
}

fn render_transform_scale_rows(
    ui: &mut Ui,
    sess: &mut TransformSession,
    row_w: f32,
    gap: f32,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let src_w = (sess.src_rect[2] - sess.src_rect[0]).abs().max(1.0);
    let src_h = (sess.src_rect[3] - sess.src_rect[1]).abs().max(1.0);

    let mut size_nodes: Vec<SizeBindingNode> = Vec::new();
    let size_changed = ui
        .push_id("editor_xform_size", |ui| {
            width_height_ratio(ui, &mut sess.size_binding, &mut size_nodes)
        })
        .inner;
    for node in size_nodes {
        semantics.push_node(
            format!("editor-xform-{}", node.id),
            node.role,
            node.label,
            Some(node.rect),
            node.enabled,
            node.selected,
            Some(node.value),
        );
    }
    sess.lock_aspect = sess
        .size_binding
        .locks
        .is_locked(comp_egui_kit::size_binding::SizeField::Ratio);
    if size_changed && !sess.size_binding.blank {
        let [w, h] = sess.size_binding.pixel_size();
        sess.scale[0] = (f64::from(w.max(1)) / src_w).clamp(0.01, 20.0);
        sess.scale[1] = (f64::from(h.max(1)) / src_h).clamp(0.01, 20.0);
        sess.sync_quad_from_affine();
    }

    // Ratio Preset dropdown (matching Crop panel)
    let label_w = 52.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);
    let [w_val, h_val] = sess.size_binding.pixel_size();
    let active_ratio = sess.lock_aspect.then_some(sess.size_binding.ratio);
    let preset_label = if let Some(r) = active_ratio {
        RATIO_PRESETS
            .iter()
            .find(|(_, pr)| (*pr - r).abs() < 1e-3)
            .map(|(lbl, _)| format!("{lbl} · {w_val}×{h_val}"))
            .unwrap_or_else(|| format!("{} · {w_val}×{h_val}", format_ratio(r)))
    } else {
        format!("Free · {w_val}×{h_val}")
    };
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Preset")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("editor_xform_ratio_preset")
            .width(ctrl_w)
            .truncate()
            .selected_text(&preset_label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(active_ratio.is_none(), "Free")
                    .clicked()
                {
                    if sess
                        .size_binding
                        .locks
                        .is_locked(comp_egui_kit::size_binding::SizeField::Ratio)
                    {
                        sess.size_binding
                            .toggle_lock(comp_egui_kit::size_binding::SizeField::Ratio);
                    }
                    sess.lock_aspect = false;
                }
                for (lbl, r) in RATIO_PRESETS {
                    let selected = active_ratio.is_some_and(|cur| (cur - r).abs() < 1e-3);
                    if ui.selectable_label(selected, lbl).clicked() {
                        sess.size_binding.set_ratio_value(r);
                        if !sess
                            .size_binding
                            .locks
                            .is_locked(comp_egui_kit::size_binding::SizeField::Ratio)
                        {
                            sess.size_binding
                                .toggle_lock(comp_egui_kit::size_binding::SizeField::Ratio);
                        }
                        sess.lock_aspect = true;
                        let [nw, nh] = sess.size_binding.pixel_size();
                        sess.scale[0] = (f64::from(nw.max(1)) / src_w).clamp(0.01, 20.0);
                        sess.scale[1] = (f64::from(nh.max(1)) / src_h).clamp(0.01, 20.0);
                        sess.sync_quad_from_affine();
                    }
                }
            });
    });
}

fn render_transform_rotate_rows(ui: &mut Ui, sess: &mut TransformSession, row_w: f32, gap: f32) {
    let mut ang = sess.angle_deg as f32;
    if labeled_scrubber(
        ui,
        &mut ang,
        &ScrubberSpec {
            id_salt: "xform_angle",
            label: "Angle",
            min: -180.0,
            max: 180.0,
            default_value: 0.0,
            step: 0.5,
            decimals: 1,
            suffix: "°",
        },
    )
    .changed()
    {
        sess.angle_deg = f64::from(ang);
        sess.sync_quad_from_affine();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let btn_w = ((row_w - gap * 2.0) / 3.0).max(48.0);
        for (lbl, delta) in [("-90°", -90.0), ("+90°", 90.0), ("180°", 180.0)] {
            let resp = ui
                .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                    ui.set_min_width(btn_w);
                    button(ui, lbl, None, ButtonVariant::Secondary, true)
                })
                .inner;
            if resp.clicked() {
                let mut next = (sess.angle_deg + delta) % 360.0;
                if next > 180.0 {
                    next -= 360.0;
                } else if next < -180.0 {
                    next += 360.0;
                }
                sess.angle_deg = next;
                sess.sync_quad_from_affine();
            }
        }
    });
}

fn render_transform_skew_rows(ui: &mut Ui, sess: &mut TransformSession) {
    let mut sk_x = sess.skew_deg[0] as f32;
    if labeled_scrubber(
        ui,
        &mut sk_x,
        &ScrubberSpec {
            id_salt: "xform_skew_h",
            label: "Skew H",
            min: -75.0,
            max: 75.0,
            default_value: 0.0,
            step: 0.25,
            decimals: 1,
            suffix: "°",
        },
    )
    .changed()
    {
        sess.skew_deg[0] = f64::from(sk_x);
        sess.sync_quad_from_affine();
    }
    let mut sk_y = sess.skew_deg[1] as f32;
    if labeled_scrubber(
        ui,
        &mut sk_y,
        &ScrubberSpec {
            id_salt: "xform_skew_v",
            label: "Skew V",
            min: -75.0,
            max: 75.0,
            default_value: 0.0,
            step: 0.25,
            decimals: 1,
            suffix: "°",
        },
    )
    .changed()
    {
        sess.skew_deg[1] = f64::from(sk_y);
        sess.sync_quad_from_affine();
    }
}

fn render_transform_warp_rows(ui: &mut Ui, sess: &mut TransformSession, row_w: f32, gap: f32) {
    let pal = active_palette(ui.ctx());
    let label_w = 52.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);
    const WARP_PRESETS: [&str; 7] = ["Custom", "Arc", "Arch", "Bulge", "Flag", "Wave", "Fish"];

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Warp")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("xform_warp_preset_combo")
            .width(ctrl_w)
            .selected_text(sess.warp_preset.as_str())
            .show_ui(ui, |ui| {
                for preset in WARP_PRESETS {
                    if ui
                        .selectable_label(sess.warp_preset == preset, preset)
                        .clicked()
                    {
                        sess.warp_preset = preset.to_owned();
                        if preset != "Custom" {
                            if sess.warp_bend.abs() < 0.01 {
                                sess.warp_bend = 0.35;
                            }
                            sess.warp_grid = editor_core::warp_preset_grid(
                                sess.src_rect,
                                preset,
                                f64::from(sess.warp_bend),
                            );
                        }
                    }
                }
            });
    });

    let mut bend_pct = sess.warp_bend * 100.0;
    if labeled_scrubber(
        ui,
        &mut bend_pct,
        &ScrubberSpec {
            id_salt: "xform_warp_bend",
            label: "Bend",
            min: -100.0,
            max: 100.0,
            default_value: 35.0,
            step: 1.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        sess.warp_bend = (bend_pct / 100.0).clamp(-1.0, 1.0);
        if sess.warp_preset == "Custom" {
            sess.warp_preset = "Arc".to_owned();
        }
        sess.warp_grid = editor_core::warp_preset_grid(
            sess.src_rect,
            &sess.warp_preset,
            f64::from(sess.warp_bend),
        );
    }
}

fn render_transform_quad_rows(ui: &mut Ui, sess: &mut TransformSession, row_w: f32, gap: f32) {
    let pal = active_palette(ui.ctx());
    let label_w = 56.0_f32;
    let half_w = ((row_w - label_w - gap * 2.0) * 0.5).max(46.0);
    for (ci, name) in ["Top-Left", "Top-Right", "Bot-Right", "Bot-Left"]
        .iter()
        .enumerate()
    {
        ui.horizontal(|ui| {
            ui.set_min_width(row_w);
            ui.set_max_width(row_w);
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_sized(
                Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
                egui::Label::new(egui::RichText::new(*name).small().color(pal.text_secondary)),
            );
            let mut q = sess.dst_quad;
            let mut changed = false;
            changed |= ui
                .add_sized(
                    Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut q[ci][0])
                        .speed(1.0)
                        .max_decimals(1)
                        .prefix("X "),
                )
                .changed();
            changed |= ui
                .add_sized(
                    Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut q[ci][1])
                        .speed(1.0)
                        .max_decimals(1)
                        .prefix("Y "),
                )
                .changed();
            if changed && editor_core::is_convex_quad(q) {
                sess.dst_quad = q;
                sess.use_homography = true;
            }
        });
    }
}

fn render_transform_options(
    ui: &mut Ui,
    sess: &mut TransformSession,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);

    // Dedicated per-mode controls (each transform type has its own focused panel)
    match sess.mode {
        TransformMode::Scale => {
            render_transform_move_rows(ui, sess, row_w, gap);
            render_transform_scale_rows(ui, sess, row_w, gap, semantics);
        }
        TransformMode::Rotate => {
            render_transform_rotate_rows(ui, sess, row_w, gap);
            render_transform_move_rows(ui, sess, row_w, gap);
        }
        TransformMode::Skew => {
            render_transform_skew_rows(ui, sess);
            render_transform_move_rows(ui, sess, row_w, gap);
        }
        TransformMode::Distort | TransformMode::Perspective => {
            render_transform_quad_rows(ui, sess, row_w, gap);
        }
        TransformMode::Warp => {
            render_transform_warp_rows(ui, sess, row_w, gap);
        }
        TransformMode::Free => {
            if sess.use_homography {
                render_transform_quad_rows(ui, sess, row_w, gap);
            } else {
                render_transform_move_rows(ui, sess, row_w, gap);
                render_transform_scale_rows(ui, sess, row_w, gap, semantics);
                render_transform_rotate_rows(ui, sess, row_w, gap);
                render_transform_skew_rows(ui, sess);
            }
        }
    }

    // Interpolation selector
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Resample")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("xform_resample_combo")
            .width(ctrl_w)
            .selected_text(sess.resample.label())
            .show_ui(ui, |ui| {
                for r in EditorResample::ALL {
                    if ui.selectable_label(sess.resample == r, r.label()).clicked() {
                        sess.resample = r;
                    }
                }
            });
    });

    ui.separator();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let reset_w = 54.0_f32;
        let btn_w = ((row_w - reset_w - gap * 2.0) * 0.5).max(56.0);
        let reset_resp = ui
            .allocate_ui(Vec2::new(reset_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(reset_w);
                button(ui, "Reset", None, ButtonVariant::Ghost, true)
            })
            .inner;
        if reset_resp.clicked() {
            sess.reset();
        }
        let apply_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Commit",
                    Some(Icon::Check),
                    ButtonVariant::Primary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-xform-commit",
            "button",
            "Commit Transform",
            apply_resp.rect,
            false,
        );
        if apply_resp.clicked() {
            intents.push(EditorUiIntent::CommitTransformRequested);
        }
        let cancel_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Cancel",
                    Some(Icon::Close),
                    ButtonVariant::Secondary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-xform-cancel",
            "button",
            "Cancel Transform",
            cancel_resp.rect,
            false,
        );
        if cancel_resp.clicked() {
            intents.push(EditorUiIntent::CancelTransformRequested);
        }
    });
}

fn render_shape_options(
    ui: &mut Ui,
    opts: &mut ShapeToolOptions,
    pen_draft: &PenDraftState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let gap = 6.0_f32;

    // Output mode segmented control (Shape | Path | Pixels)
    let mode_opts = [
        SegmentOption {
            id: "shape-mode-shape",
            label: "Shape",
            icon: None,
            tooltip: "Create/append non-destructive Vector Layer",
        },
        SegmentOption {
            id: "shape-mode-path",
            label: "Path",
            icon: None,
            tooltip: "Build work path for Selection or Brush Stroke",
        },
        SegmentOption {
            id: "shape-mode-pixels",
            label: "Pixels",
            icon: None,
            tooltip: "Rasterize directly onto active Paint Layer",
        },
    ];
    let cur_idx = ShapeOutputMode::ALL
        .iter()
        .position(|&m| m == opts.output_mode)
        .unwrap_or(0);
    let seg_out =
        segmented_control_sized(ui, &mode_opts, cur_idx, row_w, DesignTokens::CONTROL_HEIGHT);
    if let Some(idx) = seg_out.clicked_index
        && let Some(&m) = ShapeOutputMode::ALL.get(idx)
    {
        opts.output_mode = m;
    }

    // Layer creation behavior when in Shape mode (Append to active Vector Layer vs New Layer per Shape)
    if opts.output_mode == ShapeOutputMode::Shape {
        let target_opts = [
            SegmentOption {
                id: "shape-target-append",
                label: "Add to Layer",
                icon: None,
                tooltip: "Append shape to active Vector Layer (auto-creates if on Paint/Text/Adjustment)",
            },
            SegmentOption {
                id: "shape-target-new",
                label: "New Layer",
                icon: None,
                tooltip: "Always create a new Vector Layer for each drawn shape",
            },
        ];
        let target_idx = usize::from(opts.new_layer_per_shape);
        let t_out = segmented_control_sized(
            ui,
            &target_opts,
            target_idx,
            row_w,
            DesignTokens::CONTROL_HEIGHT,
        );
        if let Some(idx) = t_out.clicked_index {
            opts.new_layer_per_shape = idx == 1;
        }
    }

    // Fill & Stroke toggles
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Fill (FG)")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let _ = toggle_switch(ui, &mut opts.fill_enabled);
        });
    });
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Stroke (BG)")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let _ = toggle_switch(ui, &mut opts.stroke_enabled);
        });
    });

    if opts.stroke_enabled || opts.kind == ShapeKind::Line {
        let _ = labeled_scrubber(
            ui,
            &mut opts.stroke_width_px,
            &ScrubberSpec {
                id_salt: "shape_stroke_w",
                label: "Stroke",
                min: 0.5,
                max: 128.0,
                default_value: 3.0,
                step: 0.25,
                decimals: 1,
                suffix: " px",
            },
        );
    }

    match opts.kind {
        ShapeKind::Rect => {
            let _ = labeled_scrubber(
                ui,
                &mut opts.corner_radius,
                &ScrubberSpec {
                    id_salt: "shape_corner_r",
                    label: "Radius",
                    min: 0.0,
                    max: 256.0,
                    default_value: 0.0,
                    step: 0.5,
                    decimals: 0,
                    suffix: " px",
                },
            );
        }
        ShapeKind::Polygon | ShapeKind::Star => {
            let mut sides = opts.polygon_sides as f32;
            if labeled_scrubber(
                ui,
                &mut sides,
                &ScrubberSpec {
                    id_salt: "shape_poly_sides",
                    label: "Sides",
                    min: 3.0,
                    max: 64.0,
                    default_value: 6.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "",
                },
            )
            .changed()
            {
                opts.polygon_sides = (sides.round() as u32).clamp(3, 64);
            }
            if opts.kind == ShapeKind::Star {
                let mut ratio_pct = opts.star_inner_ratio * 100.0;
                if labeled_scrubber(
                    ui,
                    &mut ratio_pct,
                    &ScrubberSpec {
                        id_salt: "shape_star_inner",
                        label: "Inner",
                        min: 10.0,
                        max: 95.0,
                        default_value: 45.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "%",
                    },
                )
                .changed()
                {
                    opts.star_inner_ratio = (ratio_pct / 100.0).clamp(0.1, 0.95);
                }
            }
        }
        ShapeKind::Line => {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Arrow Start")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = toggle_switch(ui, &mut opts.arrow_start);
                });
            });
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Arrow End")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = toggle_switch(ui, &mut opts.arrow_end);
                });
            });
        }
        ShapeKind::Ellipse => {}
    }

    if opts.output_mode == ShapeOutputMode::Path && pen_draft.anchors.len() >= 2 {
        render_path_action_buttons(ui, row_w, gap, intents, semantics);
    }
}

fn render_pen_options(
    ui: &mut Ui,
    state: &EditorState,
    opts: &mut ShapeToolOptions,
    pen_draft: &PenDraftState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let gap = 6.0_f32;

    let mode_opts = [
        SegmentOption {
            id: "pen-mode-shape",
            label: "Shape",
            icon: None,
            tooltip: "Commit Bézier path as Vector Layer",
        },
        SegmentOption {
            id: "pen-mode-path",
            label: "Path",
            icon: None,
            tooltip: "Use path for Selection or Brush Stroke",
        },
        SegmentOption {
            id: "pen-mode-pixels",
            label: "Pixels",
            icon: None,
            tooltip: "Rasterize path onto active Paint Layer",
        },
    ];
    let cur_idx = ShapeOutputMode::ALL
        .iter()
        .position(|&m| m == opts.output_mode)
        .unwrap_or(0);
    let seg_out =
        segmented_control_sized(ui, &mode_opts, cur_idx, row_w, DesignTokens::CONTROL_HEIGHT);
    if let Some(idx) = seg_out.clicked_index
        && let Some(&m) = ShapeOutputMode::ALL.get(idx)
    {
        opts.output_mode = m;
    }

    // Fill (FG) row with live clickable color swatch + toggle
    ui.horizontal(|ui| {
        let [r, g, b, a] = state.fg_color;
        let (sw_rect, sw_resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
        ui.painter().rect_filled(
            sw_rect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(r, g, b, a),
        );
        ui.painter().rect_stroke(
            sw_rect,
            CornerRadius::same(3),
            Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        if sw_resp
            .on_hover_text("Choose Fill (Foreground) Color")
            .clicked()
        {
            intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::Foreground,
            ));
        }
        ui.label(
            egui::RichText::new("Fill (FG)")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let _ = toggle_switch(ui, &mut opts.fill_enabled);
        });
    });

    // Stroke (BG) row with live clickable color swatch + swap + toggle
    ui.horizontal(|ui| {
        let [r, g, b, a] = state.bg_color;
        let (sw_rect, sw_resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
        ui.painter().rect_filled(
            sw_rect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(r, g, b, a),
        );
        ui.painter().rect_stroke(
            sw_rect,
            CornerRadius::same(3),
            Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        if sw_resp
            .on_hover_text("Choose Border (Background) Color")
            .clicked()
        {
            intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::Background,
            ));
        }
        ui.label(
            egui::RichText::new("Border (BG)")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let _ = toggle_switch(ui, &mut opts.stroke_enabled);
            if toolbar_icon_button(
                ui,
                Icon::SwapColors,
                false,
                true,
                "Swap Fill / Border (X)",
                22.0,
            )
            .clicked()
            {
                intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
            }
        });
    });

    // Border Size scrubber (also adjustable live via `[` / `]` while drawing)
    let resp = labeled_scrubber(
        ui,
        &mut opts.stroke_width_px,
        &ScrubberSpec {
            id_salt: "pen_stroke_w",
            label: "Border",
            min: 0.5,
            max: 256.0,
            default_value: 3.0,
            step: 0.5,
            decimals: 1,
            suffix: " px",
        },
    );
    if resp.changed() && !opts.stroke_enabled {
        opts.stroke_enabled = true;
    }

    ui.label(
        egui::RichText::new(format!(
            "Anchors: {}{}",
            pen_draft.anchors.len(),
            if pen_draft.closed { " (closed)" } else { "" }
        ))
        .size(DesignTokens::TEXT_CAPTION)
        .color(pal.text_muted),
    );

    if pen_draft.anchors.len() >= 2 {
        render_path_action_buttons(ui, row_w, gap, intents, semantics);
    }
}

fn render_path_action_buttons(
    ui: &mut Ui,
    row_w: f32,
    gap: f32,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    ui.separator();
    let btn_w = ((row_w - gap) * 0.5).max(64.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let commit_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Commit",
                    Some(Icon::Check),
                    ButtonVariant::Primary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-pen-commit",
            "button",
            "Commit Path",
            commit_resp.rect,
            false,
        );
        if commit_resp.clicked() {
            intents.push(EditorUiIntent::PenCommitRequested);
        }

        let clear_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Clear",
                    Some(Icon::Close),
                    ButtonVariant::Secondary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-pen-clear",
            "button",
            "Clear Path",
            clear_resp.rect,
            false,
        );
        if clear_resp.clicked() {
            intents.push(EditorUiIntent::PenClearRequested);
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let sel_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Selection",
                    Some(Icon::SelectRect),
                    ButtonVariant::Secondary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-pen-make-sel",
            "button",
            "Make Selection",
            sel_resp.rect,
            false,
        );
        if sel_resp.clicked() {
            intents.push(EditorUiIntent::PenMakeSelectionRequested);
        }

        let stroke_resp = ui
            .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                ui.set_min_width(btn_w);
                button(
                    ui,
                    "Stroke",
                    Some(Icon::Brush),
                    ButtonVariant::Secondary,
                    true,
                )
            })
            .inner;
        push_semantic(
            semantics,
            "btn-pen-stroke",
            "button",
            "Stroke Path",
            stroke_resp.rect,
            false,
        );
        if stroke_resp.clicked() {
            intents.push(EditorUiIntent::PenStrokePathRequested);
        }
    });
}

fn render_path_select_options(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    vector_canvas: &mut VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    };
    let anchors = collect_path_anchor_refs(doc, doc_store);
    let selected = vector_canvas.selected_nodes.len();
    let all_selected = !anchors.is_empty()
        && anchors
            .iter()
            .all(|node| vector_canvas.selected_nodes.contains(node));
    ui.label(
        egui::RichText::new(format!(
            "Path nodes: {selected} selected · {} available",
            anchors.len()
        ))
        .size(DesignTokens::TEXT_CAPTION)
        .color(pal.text_secondary),
    );
    let can_all = !anchors.is_empty() && !all_selected;
    let resp = button(
        ui,
        "Select All Nodes",
        Some(Icon::DirectSelect),
        ButtonVariant::Secondary,
        can_all,
    );
    semantics.push_node(
        "btn-path-select-all-nodes",
        "button",
        "Select All Nodes",
        Some(resp.rect),
        can_all,
        false,
        None,
    );
    if resp.clicked() && can_all {
        set_selected_path_nodes(vector_canvas, doc.id, anchors);
    }
    let can_clear = selected > 0;
    let resp = button(
        ui,
        "Deselect Nodes",
        Some(Icon::Close),
        ButtonVariant::Secondary,
        can_clear,
    );
    semantics.push_node(
        "btn-path-deselect-nodes",
        "button",
        "Deselect Nodes",
        Some(resp.rect),
        can_clear,
        false,
        None,
    );
    if resp.clicked() && can_clear {
        clear_path_node_selection(vector_canvas);
    }

    ui.add_space(DesignTokens::SPACE_SM);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("Node Operations")
            .size(DesignTokens::TEXT_CAPTION)
            .strong()
            .color(pal.text_primary),
    );
    ui.add_space(4.0);

    if vector_canvas.node_round_radius_px <= 0.0 {
        vector_canvas.node_round_radius_px = 12.0;
    }
    let has_node = selected >= 1;
    let has_two_nodes = selected >= 2;
    let half_w = ((ui.available_width() - 6.0) * 0.5).max(76.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui
            .add_enabled(
                has_node,
                egui::Button::new("Delete")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Delete selected node(s) (Del)")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Delete,
            ));
        }
        if ui
            .add_enabled(
                has_node,
                egui::Button::new("Add Node")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Insert midpoint node after selected node(s)")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::AddMidpoint,
            ));
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui
            .add_enabled(
                has_node,
                egui::Button::new("Corner")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Convert selected node(s) to sharp corner")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::ToCorner,
            ));
        }
        if ui
            .add_enabled(
                has_node,
                egui::Button::new("Smooth")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Convert selected node(s) to smooth Bézier curve")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::ToSmooth,
            ));
        }
    });
    ui.add_space(4.0);
    labeled_scrubber(
        ui,
        &mut vector_canvas.node_round_radius_px,
        &ScrubberSpec {
            id_salt: "path_node_round_radius",
            label: "Round R",
            min: 1.0,
            max: 120.0,
            default_value: 12.0,
            suffix: " px",
            decimals: 0,
            step: 1.0,
        },
    );
    ui.add_space(4.0);
    if ui
        .add_enabled(
            has_node,
            egui::Button::new("Round Corner").min_size(Vec2::new(
                ui.available_width(),
                DesignTokens::CONTROL_HEIGHT,
            )),
        )
        .on_hover_text("Round/fillet selected corner node(s)")
        .clicked()
    {
        intents.push(EditorUiIntent::PathNodeOpRequested(
            editor_protocol::PathNodeOp::RoundCorner {
                radius_px: vector_canvas.node_round_radius_px,
            },
        ));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui
            .add_enabled(
                has_two_nodes,
                egui::Button::new("Join Nodes")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Join two selected endpoint nodes")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Join,
            ));
        }
        if ui
            .add_enabled(
                has_node,
                egui::Button::new("Cut / Break")
                    .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
            )
            .on_hover_text("Open closed path or split open path at selected node")
            .clicked()
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Break,
            ));
        }
    });
    ui.add_space(4.0);
    if ui
        .add_enabled(
            has_two_nodes,
            egui::Button::new("Delete Segment").min_size(Vec2::new(
                ui.available_width(),
                DesignTokens::CONTROL_HEIGHT,
            )),
        )
        .on_hover_text("Delete the segment between two adjacent selected nodes")
        .clicked()
    {
        intents.push(EditorUiIntent::PathNodeOpRequested(
            editor_protocol::PathNodeOp::DeleteSegment,
        ));
    }

    if has_two_nodes {
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Transform Nodes")
                .size(DesignTokens::TEXT_CAPTION)
                .strong()
                .color(pal.text_secondary),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (lbl, sc, ang) in [("-10%", 0.9f32, 0.0f32), ("+10%", 1.1, 0.0)] {
                if ui
                    .add(
                        egui::Button::new(lbl)
                            .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
                    )
                    .clicked()
                {
                    let targets = transform_selected_nodes_targets(
                        doc,
                        doc_store,
                        &vector_canvas.selected_nodes,
                        sc,
                        ang,
                    );
                    if !targets.is_empty() {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::MoveVectorPathNodes {
                                nodes: targets,
                                gesture_id: None,
                            },
                        ));
                    }
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (lbl, ang) in [("Rot -15°", -15.0f32), ("Rot +15°", 15.0f32)] {
                if ui
                    .add(
                        egui::Button::new(lbl)
                            .min_size(Vec2::new(half_w, DesignTokens::CONTROL_HEIGHT)),
                    )
                    .clicked()
                {
                    let targets = transform_selected_nodes_targets(
                        doc,
                        doc_store,
                        &vector_canvas.selected_nodes,
                        1.0,
                        ang,
                    );
                    if !targets.is_empty() {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::MoveVectorPathNodes {
                                nodes: targets,
                                gesture_id: None,
                            },
                        ));
                    }
                }
            }
        });
    }

    ui.add_space(DesignTokens::SPACE_SM);
    let active_layer = doc
        .active_layer_id
        .and_then(|id| doc.layers.iter().find(|l| l.id == id));
    if let Some(layer) = active_layer
        && layer.kind == LayerKind::Vector
    {
        let can_rast = !layer.locked;
        let resp = button(
            ui,
            "Rasterize Layer",
            Some(Icon::Layers),
            ButtonVariant::Secondary,
            can_rast,
        );
        semantics.push_node(
            "btn-path-rasterize",
            "button",
            "Rasterize Layer",
            Some(resp.rect),
            can_rast,
            false,
            None,
        );
        if resp.clicked() && can_rast {
            intents.push(EditorUiIntent::Command(EditorCommand::RasterizeLayer {
                layer_id: layer.id,
            }));
        }
    } else {
        ui.label(
            egui::RichText::new("Click a vector shape on the canvas to reveal its nodes")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
    }
}

/// Shared pure-vector 3×3 anchor selector (`egui::Painter` rects/dots, zero font glyphs).
/// Used by both `Crop` Tool Options and `Canvas Size…` modal.
pub fn anchor_3x3_grid(
    ui: &mut Ui,
    current: CropAnchor,
    label_w: f32,
    gap: f32,
    semantics: &mut SemanticCollector,
    id_prefix: &str,
) -> Option<CropAnchor> {
    let pal = active_palette(ui.ctx());
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            Vec2::new(label_w, 64.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(label_w, 64.0));
                ui.set_max_size(Vec2::new(label_w, 64.0));
                ui.add(egui::Label::new(
                    egui::RichText::new("Anchor")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                ));
            },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(2.0);
            for (r_idx, row) in CropAnchor::ALL_ROWS.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                    for (c_idx, &anchor) in row.iter().enumerate() {
                        let selected = current == anchor;
                        let (cell_rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                        let fill = if selected {
                            pal.accent
                        } else if resp.hovered() {
                            pal.bg_hover
                        } else {
                            pal.bg_elevated
                        };
                        let stroke_col = if selected { pal.accent } else { pal.border };
                        let p = ui.painter();
                        p.rect_filled(cell_rect, CornerRadius::same(3), fill);
                        p.rect_stroke(
                            cell_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.0, stroke_col),
                            egui::StrokeKind::Inside,
                        );
                        if selected {
                            let dot = Rect::from_center_size(cell_rect.center(), Vec2::splat(6.0));
                            p.rect_filled(dot, CornerRadius::same(1), egui::Color32::WHITE);
                        } else {
                            p.circle_filled(cell_rect.center(), 1.8, pal.text_muted);
                        }
                        let resp = resp.on_hover_text(anchor.label());
                        semantics.push_node(
                            format!("{id_prefix}-anchor-{r_idx}-{c_idx}"),
                            "button",
                            anchor.label(),
                            Some(cell_rect),
                            true,
                            selected,
                            None,
                        );
                        if resp.clicked() {
                            clicked = Some(anchor);
                        }
                    }
                });
            }
        });
    });
    clicked
}

/// Height of the pinned Canvas Background row + trailing divider + control row so the spring
/// leaves exact room and keeps both the Background row and bottom controls pinned cleanly.
fn layer_controls_reserve(ui: &Ui) -> f32 {
    // Background row (34pt) + divider (10pt) + control row (TOOLBAR_BTN_SIZE) + spacers + 4pt DPI cushion
    34.0 + 10.0 + 6.0 + 6.0 + 4.0 + 4.0 + 4.0 * ui.spacing().item_spacing.y + TOOLBAR_BTN_SIZE
}

#[allow(clippy::too_many_arguments)]
fn render_vector_child_rows(
    ui: &mut Ui,
    doc: &DocumentSummary,
    layer: &LayerSummary,
    vector_canvas: &mut VectorCanvasState,
    layers_ui: &mut LayersPanelUiState<'_>,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let items = &layer.vector_items;
    if items.is_empty() {
        return;
    }
    for (display_idx, item) in items.iter().enumerate().rev() {
        let original_idx = items.len() - 1 - display_idx;
        let is_selected = vector_canvas
            .selected_objects
            .contains(&EditorObjectRef::VectorItem {
                layer_id: layer.id,
                item_id: item.id,
            });
        let bg = if is_selected {
            pal.bg_selected
        } else {
            pal.bg_hover
        };
        let stroke = if is_selected {
            Stroke::new(1.0, pal.accent)
        } else {
            Stroke::NONE
        };
        let is_renaming = layers_ui
            .rename_vector_item
            .as_ref()
            .is_some_and(|(lid, iid, _)| *lid == layer.id && *iid == item.id);
        let mut text = layers_ui
            .rename_vector_item
            .as_ref()
            .filter(|(lid, iid, _)| *lid == layer.id && *iid == item.id)
            .map(|(_, _, value)| value.clone())
            .unwrap_or_else(|| item.name.clone());
        let row_rect = Frame::new()
            .fill(bg)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(3))
            .outer_margin(Margin {
                left: 16,
                right: 0,
                top: 0,
                bottom: 0,
            })
            .inner_margin(Margin::symmetric(4, 2))
            .show(ui, |ui| {
                let row_w = ui.available_width().max(80.0);
                ui.set_min_width(row_w);
                ui.set_max_width(row_w);
                ui.horizontal(|ui| {
                    ui.set_min_width(row_w);
                    ui.set_max_width(row_w);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (eye_r, eye_resp) =
                        ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                    paint_icon(
                        ui.painter(),
                        eye_r,
                        if item.visible {
                            Icon::Eye
                        } else {
                            Icon::EyeOff
                        },
                        if item.visible {
                            pal.text_primary
                        } else {
                            pal.text_muted
                        },
                    );
                    if eye_resp.clicked() {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::SetVectorItemVisible {
                                layer_id: layer.id,
                                item_id: item.id,
                                visible: !item.visible,
                            },
                        ));
                    }
                    let (lock_r, lock_resp) =
                        ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                    paint_icon(
                        ui.painter(),
                        lock_r,
                        if item.locked {
                            Icon::Lock
                        } else {
                            Icon::Unlock
                        },
                        if item.locked {
                            pal.text_primary
                        } else {
                            pal.text_muted
                        },
                    );
                    if lock_resp.clicked() {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::SetVectorItemLocked {
                                layer_id: layer.id,
                                item_id: item.id,
                                locked: !item.locked,
                            },
                        ));
                    }
                    let name_w = ui.available_width().max(40.0);
                    if is_renaming {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut text)
                                .desired_width(name_w)
                                .font(egui::TextStyle::Body),
                        );
                        if resp.changed() {
                            *layers_ui.rename_vector_item = Some((layer.id, item.id, text.clone()));
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            *layers_ui.rename_vector_item = None;
                        } else if resp.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::RenameVectorItem {
                                    layer_id: layer.id,
                                    item_id: item.id,
                                    name: text,
                                },
                            ));
                            *layers_ui.rename_vector_item = None;
                        }
                    } else {
                        let (name_r, name_resp) = ui
                            .allocate_exact_size(Vec2::new(name_w, 20.0), Sense::click_and_drag());
                        let fg = if item.visible {
                            pal.text_primary
                        } else {
                            pal.text_muted
                        };
                        let mut job = egui::text::LayoutJob::single_section(
                            format!("{} ({})", item.name, item.kind),
                            egui::TextFormat::simple(egui::FontId::proportional(11.0), fg),
                        );
                        job.wrap = egui::text::TextWrapping {
                            max_width: (name_r.width() - 8.0).max(8.0),
                            max_rows: 1,
                            break_anywhere: false,
                            overflow_character: Some('…'),
                        };
                        let galley = ui.painter().layout_job(job);
                        ui.painter().galley(
                            egui::pos2(
                                name_r.left() + 4.0,
                                name_r.center().y - galley.size().y * 0.5,
                            ),
                            galley,
                            fg,
                        );
                        if name_resp.drag_started() {
                            *layers_ui.drag_reorder_item = Some((layer.id, item.id));
                        } else if name_resp.clicked() {
                            clear_path_node_selection(vector_canvas);
                            vector_canvas.selection_doc = Some(doc.id);
                            vector_canvas.selection_layer = Some(layer.id);
                            vector_canvas.selected_objects = vec![EditorObjectRef::VectorItem {
                                layer_id: layer.id,
                                item_id: item.id,
                            }];
                        } else if name_resp.double_clicked() {
                            *layers_ui.rename_vector_item =
                                Some((layer.id, item.id, item.name.clone()));
                        }
                    }
                });
            })
            .response
            .rect;
        // Drop reorder for item rows (only when pointer releases over this row).
        if !ui.input(|i| i.pointer.primary_down())
            && ui
                .input(|i| i.pointer.latest_pos())
                .is_some_and(|p| row_rect.contains(p))
            && let Some((source_layer, source_item)) = layers_ui.drag_reorder_item.take()
            && source_layer == layer.id
            && source_item != item.id
        {
            intents.push(EditorUiIntent::Command(EditorCommand::ReorderVectorItem {
                layer_id: layer.id,
                item_id: source_item,
                new_index: original_idx,
            }));
        }
        push_semantic(
            semantics,
            format!("vector-item-row-{}-{}", layer.id.0, item.id.0),
            "listitem",
            item.name.clone(),
            row_rect,
            is_selected,
        );
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        *layers_ui.drag_reorder_item = None;
    }
}

fn render_layers_body(
    ui: &mut Ui,
    state: &EditorState,
    layers_ui: &mut LayersPanelUiState<'_>,
    vector_canvas: &mut VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        sidebar_spring(ui);
        return;
    };

    let active_layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));

    if let Some(layer) = active_layer {
        let mut blend = layer.blend_mode;
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Blend")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );
            ComboBox::from_id_salt("editor_layer_blend_mode")
                .selected_text(blend.label())
                .width(ui.available_width().max(110.0))
                .show_ui(ui, |ui| {
                    for mode in BlendMode::ALL {
                        ui.selectable_value(&mut blend, mode, mode.label());
                    }
                });
        });
        if blend != layer.blend_mode {
            intents.push(EditorUiIntent::Command(EditorCommand::SetLayerBlendMode {
                layer_id: layer.id,
                blend_mode: blend,
            }));
        }

        let mut opacity_pct = (layer.opacity * 100.0).round();
        let scrub = labeled_scrubber(
            ui,
            &mut opacity_pct,
            &ScrubberSpec {
                id_salt: "editor_layer_opacity",
                label: "Opacity",
                min: 0.0,
                max: 100.0,
                default_value: 100.0,
                step: 1.0,
                decimals: 0,
                suffix: "%",
            },
        );
        if scrub.drag_started() {
            *layers_ui.next_gesture_seq += 1;
            *layers_ui.opacity_gesture_id =
                Some(format!("opacity-{}", *layers_ui.next_gesture_seq));
        }
        if scrub.changed() {
            intents.push(EditorUiIntent::Command(EditorCommand::SetLayerOpacity {
                layer_id: layer.id,
                opacity: (opacity_pct / 100.0).clamp(0.0, 1.0),
                gesture_id: layers_ui.opacity_gesture_id.clone(),
            }));
        }
        if scrub.drag_stopped() {
            *layers_ui.opacity_gesture_id = None;
        }
        ui.add_space(4.0);
    }

    let mut drop_target: Option<usize> = None;
    let mut mask_drop_target: Option<LayerId> = None;
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let primary_down = ui.input(|i| i.pointer.primary_down());

    egui::ScrollArea::vertical()
        .id_salt("editor_layers_scroll")
        .auto_shrink([false, true])
        .max_height(ui.available_height().max(120.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let total_layers = doc.layers.len();
            for (rev_idx, layer) in doc.layers.iter().rev().enumerate() {
                // Skip descendants of collapsed Layer Groups and compute tree indent depth
                let mut group_depth = 0usize;
                let mut collapsed_ancestor = false;
                let mut cur_parent = layer.parent_id;
                while let Some(pid) = cur_parent
                    && group_depth < 12
                {
                    group_depth += 1;
                    if let Some(p) = doc.layers.iter().find(|l| l.id == pid) {
                        if !p.group_expanded {
                            collapsed_ancestor = true;
                            break;
                        }
                        cur_parent = p.parent_id;
                    } else {
                        break;
                    }
                }
                if collapsed_ancestor {
                    continue;
                }
                let bottom_idx = total_layers - 1 - rev_idx;
                let is_active = doc.active_layer_id == Some(layer.id);
                let is_selected = doc.selected_layer_ids.contains(&layer.id);
                let is_dragged = *layers_ui.drag_reorder_layer == Some(layer.id);
                let is_clip_base = doc
                    .layers
                    .get(bottom_idx + 1)
                    .is_some_and(|above| above.clipped_to_below);
                let bg = if is_dragged {
                    pal.bg_pressed
                } else if is_active {
                    pal.bg_selected
                } else if is_selected {
                    pal.bg_hover
                } else {
                    pal.bg_elevated
                };
                let stroke = if is_active {
                    Stroke::new(1.0, pal.accent)
                } else {
                    Stroke::new(1.0, pal.border)
                };

                let mut ctx_handled = false;
                let mut child_primary_handled = false;
                let row_resp = Frame::new()
                    .fill(bg)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            if group_depth > 0 {
                                ui.add_space(group_depth as f32 * 14.0);
                            }

                            if layer.kind == LayerKind::Group {
                                let expanded = layer.group_expanded;
                                let (chev_r, chev_resp) =
                                    ui.allocate_exact_size(Vec2::splat(12.0), Sense::click());
                                paint_icon(
                                    ui.painter(),
                                    chev_r,
                                    if expanded {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    },
                                    pal.text_muted,
                                );
                                if chev_resp.clicked() {
                                    child_primary_handled = true;
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::SetGroupExpanded {
                                            layer_id: layer.id,
                                            expanded: !expanded,
                                        },
                                    ));
                                }
                            } else if layer.kind == LayerKind::Vector {
                                let expanded =
                                    layers_ui.expanded_vector_layers.contains(&layer.id);
                                let (chev_r, chev_resp) =
                                    ui.allocate_exact_size(Vec2::splat(12.0), Sense::click());
                                paint_icon(
                                    ui.painter(),
                                    chev_r,
                                    if expanded {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    },
                                    pal.text_muted,
                                );
                                if chev_resp.clicked() {
                                    child_primary_handled = true;
                                    if expanded {
                                        layers_ui.expanded_vector_layers.remove(&layer.id);
                                    } else {
                                        layers_ui
                                            .expanded_vector_layers
                                            .insert(layer.id);
                                    }
                                }
                            }

                            let vis_icon = if layer.visible {
                                Icon::Eye
                            } else {
                                Icon::EyeOff
                            };
                            let (vis_r, vis_resp) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                            paint_icon(
                                ui.painter(),
                                vis_r,
                                vis_icon,
                                if layer.visible {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                },
                            );
                            if vis_resp
                                .on_hover_text("Toggle visibility (Alt+Click: Solo)")
                                .clicked()
                            {
                                child_primary_handled = true;
                                let alt = ui.input(|i| i.modifiers.alt);
                                if alt {
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::SoloLayerVisibility {
                                            layer_id: layer.id,
                                        },
                                    ));
                                } else {
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::SetLayerVisibility {
                                            layer_id: layer.id,
                                            visible: !layer.visible,
                                        },
                                    ));
                                }
                            }

                            if layer.clipped_to_below {
                                ui.add_space(12.0);
                            }

                            // Layer Thumbnail (24×24)
                            let (thumb_r, thumb_resp) =
                                ui.allocate_exact_size(Vec2::splat(24.0), Sense::click_and_drag());
                            paint_alpha_checkerboard(ui.painter(), thumb_r, 4.0);
                            if let Some(tex) = ensure_layer_thumb_texture(
                                ui.ctx(),
                                layers_ui.doc_store,
                                layers_ui.thumbs,
                                doc.id,
                                layer.id,
                                layer.thumb_revision,
                            ) {
                                ui.painter().image(
                                    tex.id(),
                                    thumb_r,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    egui::Color32::WHITE,
                                );
                            }
                            let pixels_focused = is_active
                                && (!layer.has_mask
                                    || doc.active_edit_target == LayerEditTarget::Pixels);
                            ui.painter().rect_stroke(
                                thumb_r,
                                CornerRadius::same(2),
                                if pixels_focused {
                                    Stroke::new(1.5, pal.accent)
                                } else {
                                    Stroke::new(1.0, pal.border_strong)
                                },
                                egui::StrokeKind::Middle,
                            );
                            if thumb_resp.drag_started() {
                                *layers_ui.drag_reorder_layer = Some(layer.id);
                            }
                            if thumb_resp.secondary_clicked() {
                                let pos = thumb_resp
                                    .interact_pointer_pos()
                                    .or(pointer_pos)
                                    .unwrap_or(thumb_r.center());
                                intents.push(EditorUiIntent::OpenLayerContextMenu {
                                    target: LayerContextTarget::Layer(layer.id),
                                    pos,
                                });
                                ctx_handled = true;
                            }
                            let thumb_clicked = thumb_resp
                                .on_hover_text("Ctrl+Click: Load selection from layer")
                                .clicked();
                            if thumb_clicked {
                                child_primary_handled = true;
                                let (ctrl, shift, alt) = ui.input(|i| {
                                    (
                                        i.modifiers.ctrl || i.modifiers.command,
                                        i.modifiers.shift,
                                        i.modifiers.alt,
                                    )
                                });
                                if ctrl {
                                    let mode = if shift && alt {
                                        SelectionMode::Intersect
                                    } else if shift {
                                        SelectionMode::Add
                                    } else if alt {
                                        SelectionMode::Subtract
                                    } else {
                                        SelectionMode::Replace
                                    };
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::LoadSelectionFromLayer {
                                            layer_id: layer.id,
                                            mode,
                                        },
                                    ));
                                } else {
                                    select_layer_click(ui, doc, layer.id, intents);
                                    if layer.has_mask
                                        && doc.active_edit_target != LayerEditTarget::Pixels
                                    {
                                        intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerEditTarget {
                                                layer_id: layer.id,
                                                target: LayerEditTarget::Pixels,
                                            },
                                        ));
                                    }
                                }
                            }

                            // Mask Link Chain + Mask Thumbnail (Photoshop-style)
                            if layer.has_mask {
                                let (link_r, link_resp) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                                paint_chain_link_icon(
                                    ui.painter(),
                                    link_r,
                                    layer.mask_linked,
                                    if layer.mask_linked {
                                        pal.text_primary
                                    } else {
                                        pal.text_muted
                                    },
                                );
                                if link_resp
                                    .on_hover_text(if layer.mask_linked {
                                        "Unlink layer and mask"
                                    } else {
                                        "Link layer and mask"
                                    })
                                    .clicked()
                                {
                                    child_primary_handled = true;
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::SetLayerMaskLinked {
                                            layer_id: layer.id,
                                            linked: !layer.mask_linked,
                                        },
                                    ));
                                }

                                let (mask_r, mask_resp) = ui
                                    .allocate_exact_size(Vec2::splat(24.0), Sense::click_and_drag());
                                ui.painter().rect_filled(
                                    mask_r,
                                    CornerRadius::same(2),
                                    egui::Color32::from_gray(24),
                                );
                                if let Some(tex) = ensure_layer_mask_thumb_texture(
                                    ui.ctx(),
                                    layers_ui.doc_store,
                                    layers_ui.mask_thumbs,
                                    doc.id,
                                    layer.id,
                                    layer.mask_thumb_revision,
                                ) {
                                    ui.painter().image(
                                        tex.id(),
                                        mask_r,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        egui::Color32::WHITE,
                                    );
                                }
                                let mask_focused = is_active
                                    && doc.active_edit_target == LayerEditTarget::Mask;
                                ui.painter().rect_stroke(
                                    mask_r,
                                    CornerRadius::same(2),
                                    if mask_focused {
                                        Stroke::new(1.5, pal.accent)
                                    } else {
                                        Stroke::new(1.0, pal.border_strong)
                                    },
                                    egui::StrokeKind::Middle,
                                );
                                if !layer.mask_enabled {
                                    let x_stroke =
                                        Stroke::new(1.5, egui::Color32::from_rgb(220, 64, 64));
                                    let inner = mask_r.shrink(3.0);
                                    ui.painter().line_segment(
                                        [inner.left_top(), inner.right_bottom()],
                                        x_stroke,
                                    );
                                    ui.painter().line_segment(
                                        [inner.right_top(), inner.left_bottom()],
                                        x_stroke,
                                    );
                                }
                                if mask_resp.drag_started() {
                                    *layers_ui.drag_mask_layer = Some(layer.id);
                                }
                                if mask_resp.secondary_clicked() {
                                    let pos = mask_resp
                                        .interact_pointer_pos()
                                        .or(pointer_pos)
                                        .unwrap_or(mask_r.center());
                                    intents.push(EditorUiIntent::OpenLayerContextMenu {
                                        target: LayerContextTarget::Mask(layer.id),
                                        pos,
                                    });
                                    ctx_handled = true;
                                }
                                let mask_clicked = mask_resp
                                    .on_hover_text(
                                        "Layer Mask (Click: Edit, Shift: Disable, Alt: Solo, Ctrl: Select)",
                                    )
                                    .clicked();
                                if mask_clicked {
                                    child_primary_handled = true;
                                    let (ctrl, shift, alt) = ui.input(|i| {
                                        (
                                            i.modifiers.ctrl || i.modifiers.command,
                                            i.modifiers.shift,
                                            i.modifiers.alt,
                                        )
                                    });
                                    if ctrl {
                                        let mode = if shift && alt {
                                            SelectionMode::Intersect
                                        } else if shift {
                                            SelectionMode::Add
                                        } else if alt {
                                            SelectionMode::Subtract
                                        } else {
                                            SelectionMode::Replace
                                        };
                                        intents.push(EditorUiIntent::Command(
                                            EditorCommand::LoadSelectionFromMask {
                                                layer_id: layer.id,
                                                mode,
                                            },
                                        ));
                                    } else if shift {
                                        intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerMaskEnabled {
                                                layer_id: layer.id,
                                                enabled: !layer.mask_enabled,
                                            },
                                        ));
                                    } else if alt {
                                        intents.push(EditorUiIntent::ToggleMaskViewMode {
                                            layer_id: layer.id,
                                            mode: MaskViewMode::Solo,
                                        });
                                    } else {
                                        if !is_active {
                                            intents.push(EditorUiIntent::Command(
                                                EditorCommand::SelectLayers {
                                                    layer_ids: vec![layer.id],
                                                    active_layer_id: Some(layer.id),
                                                },
                                            ));
                                        }
                                        intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerEditTarget {
                                                layer_id: layer.id,
                                                target: LayerEditTarget::Mask,
                                            },
                                        ));
                                    }
                                }
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let lock_icon = if layer.locked {
                                        Icon::Lock
                                    } else {
                                        Icon::Unlock
                                    };
                                    let (lr, lresp) =
                                        ui.allocate_exact_size(Vec2::splat(15.0), Sense::click());
                                    paint_icon(
                                        ui.painter(),
                                        lr,
                                        lock_icon,
                                        if layer.locked {
                                            pal.accent
                                        } else {
                                            pal.text_muted
                                        },
                                    );
                                    if lresp.on_hover_text("Toggle layer lock").clicked() {
                                        child_primary_handled = true;
                                        intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerLocked {
                                                layer_id: layer.id,
                                                locked: !layer.locked,
                                            },
                                        ));
                                    }

                                    let name_str = if layer.clipped_to_below {
                                        format!("↳ {}", layer.name)
                                    } else {
                                        layer.name.clone()
                                    };
                                    let mut name_rt = egui::RichText::new(&name_str)
                                        .size(DesignTokens::TEXT_CONTROL)
                                        .color(if layer.visible {
                                            pal.text_primary
                                        } else {
                                            pal.text_muted
                                        });
                                    if is_clip_base {
                                        name_rt = name_rt.underline();
                                    }
                                    let name_w = ui.available_width().max(40.0);
                                    let kind_badge: Option<(&str, Color32)> = match layer.kind {
                                        LayerKind::Vector => Some(("V", pal.accent)),
                                        LayerKind::Text => {
                                            Some(("T", Color32::from_rgb(100, 200, 140)))
                                        }
                                        LayerKind::Adjustment => {
                                            Some(("Adj", Color32::from_rgb(230, 170, 75)))
                                        }
                                        _ => None,
                                    };
                                    let (name_rect, lbl_resp) = ui.allocate_exact_size(
                                        Vec2::new(name_w, 24.0),
                                        Sense::click_and_drag(),
                                    );
                                    ui.scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(name_rect)
                                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                        |ui| {
                                            let badge_w = match kind_badge {
                                                Some(("Adj", _)) => 26.0,
                                                Some(_) => 18.0,
                                                None => 0.0,
                                            };
                                            let avail_text = if badge_w > 0.0 {
                                                (name_w - badge_w - 4.0).max(24.0)
                                            } else {
                                                name_w
                                            };
                                            truncated_label(ui, name_rt, avail_text);
                                            if let Some((badge_txt, badge_col)) = kind_badge {
                                                let (badge_rect, _) = ui.allocate_exact_size(
                                                    Vec2::new(badge_w, 14.0),
                                                    Sense::empty(),
                                                );
                                                ui.painter().rect_filled(
                                                    badge_rect,
                                                    CornerRadius::same(3),
                                                    badge_col.gamma_multiply(0.22),
                                                );
                                                ui.painter().text(
                                                    badge_rect.center(),
                                                    egui::Align2::CENTER_CENTER,
                                                    badge_txt,
                                                    egui::FontId::proportional(9.0),
                                                    badge_col,
                                                );
                                            }
                                        },
                                    );
                                    if lbl_resp.drag_started() {
                                        child_primary_handled = true;
                                        *layers_ui.drag_reorder_layer = Some(layer.id);
                                    } else if lbl_resp.secondary_clicked() {
                                        let pos = lbl_resp
                                            .interact_pointer_pos()
                                            .or(pointer_pos)
                                            .unwrap_or(lbl_resp.rect.center());
                                        intents.push(EditorUiIntent::OpenLayerContextMenu {
                                            target: LayerContextTarget::Layer(layer.id),
                                            pos,
                                        });
                                        ctx_handled = true;
                                    } else if lbl_resp.double_clicked() {
                                        child_primary_handled = true;
                                        intents.push(EditorUiIntent::StartRenameLayer(
                                            layer.id,
                                            layer.name.clone(),
                                        ));
                                    } else if lbl_resp.clicked() {
                                        child_primary_handled = true;
                                        select_layer_click(ui, doc, layer.id, intents);
                                        if state.active_tool == EditorTool::ObjectSelect {
                                            set_selected_layer_objects(
                                                vector_canvas,
                                                doc.id,
                                                vec![layer.id],
                                            );
                                        }
                                        if layer.has_mask
                                            && doc.active_edit_target != LayerEditTarget::Pixels
                                        {
                                            intents.push(EditorUiIntent::Command(
                                                EditorCommand::SetLayerEditTarget {
                                                    layer_id: layer.id,
                                                    target: LayerEditTarget::Pixels,
                                                },
                                            ));
                                        }
                                    }
                                },
                            );
                        });
                    })
                    .response;

                if layer.kind == LayerKind::Vector
                    && layers_ui.expanded_vector_layers.contains(&layer.id)
                {
                    render_vector_child_rows(
                        ui,
                        doc,
                        layer,
                        vector_canvas,
                        layers_ui,
                        intents,
                        semantics,
                    );
                }

                // Row background click, right-click & Alt+Click seam clipping toggle.
                // NOTE: Do NOT call `row_resp.interact(Sense::click())` after rendering children —
                // in egui that registers a clickable widget on top of all child widgets and blocks
                // clicks on Eye, Thumbnails, Link, Name, and Lock.
                if !child_primary_handled
                    && ui.rect_contains_pointer(row_resp.rect)
                    && ui.input(|i| !i.modifiers.alt && i.pointer.primary_clicked())
                {
                    select_layer_click(ui, doc, layer.id, intents);
                    if state.active_tool == EditorTool::ObjectSelect {
                        clear_path_node_selection(vector_canvas);
                        set_selected_layer_objects(vector_canvas, doc.id, vec![layer.id]);
                    }
                    if layer.has_mask && doc.active_edit_target != LayerEditTarget::Pixels {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::SetLayerEditTarget {
                                layer_id: layer.id,
                                target: LayerEditTarget::Pixels,
                            },
                        ));
                    }
                }
                if !ctx_handled
                    && ui.rect_contains_pointer(row_resp.rect)
                    && ui.input(|i| i.pointer.secondary_clicked())
                {
                    let pos = pointer_pos.unwrap_or(row_resp.rect.center());
                    intents.push(EditorUiIntent::OpenLayerContextMenu {
                        target: LayerContextTarget::Layer(layer.id),
                        pos,
                    });
                }
                if bottom_idx > 0
                    && ui.rect_contains_pointer(row_resp.rect)
                    && ui.input(|i| i.modifiers.alt && i.pointer.primary_clicked())
                    && let Some(pos) = pointer_pos
                    && row_resp.rect.x_range().contains(pos.x)
                    && (pos.y - row_resp.rect.bottom()).abs() <= 4.0
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerClipped {
                        layer_id: layer.id,
                        clipped: !layer.clipped_to_below,
                    }));
                }

                // Visual drop indicator when dragging another layer over this row
                if let Some(drag_id) = *layers_ui.drag_reorder_layer
                    && drag_id != layer.id
                    && let Some(pos) = pointer_pos
                    && row_resp.rect.contains(pos)
                {
                    let upper_half = pos.y < row_resp.rect.center().y;
                    let line_y = if upper_half {
                        row_resp.rect.top()
                    } else {
                        row_resp.rect.bottom()
                    };
                    ui.painter().line_segment(
                        [
                            Pos2::new(row_resp.rect.left(), line_y),
                            Pos2::new(row_resp.rect.right(), line_y),
                        ],
                        Stroke::new(2.0, pal.accent),
                    );
                    drop_target = Some(bottom_idx);
                }

                // Visual drop indicator when dragging a mask over another layer row
                if let Some(drag_mask_id) = *layers_ui.drag_mask_layer
                    && drag_mask_id != layer.id
                    && let Some(pos) = pointer_pos
                    && row_resp.rect.contains(pos)
                {
                    ui.painter().rect_stroke(
                        row_resp.rect,
                        CornerRadius::same(4),
                        Stroke::new(1.5, pal.accent),
                        egui::StrokeKind::Middle,
                    );
                    mask_drop_target = Some(layer.id);
                }

                // Optional LayerProperties Color Tag accent bar on left edge of the row
                if let Some([tr, tg, tb]) = layer.properties.as_ref().and_then(|p| p.color_tag) {
                    let bar = Rect::from_min_max(
                        Pos2::new(row_resp.rect.left() + 1.0, row_resp.rect.top() + 3.0),
                        Pos2::new(row_resp.rect.left() + 4.5, row_resp.rect.bottom() - 3.0),
                    );
                    ui.painter().rect_filled(
                        bar,
                        CornerRadius::same(2),
                        Color32::from_rgb(tr, tg, tb),
                    );
                }

                push_semantic(
                    semantics,
                    format!("layer-row-{}", layer.id.0),
                    "listitem",
                    &layer.name,
                    row_resp.rect,
                    is_active,
                );
            }
        });

    if !primary_down
        && let Some(drag_id) = layers_ui.drag_reorder_layer.take()
        && let Some(target_idx) = drop_target
    {
        intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
            layer_id: drag_id,
            new_index: target_idx,
        }));
    }

    if !primary_down
        && let Some(from_layer_id) = layers_ui.drag_mask_layer.take()
        && let Some(to_layer_id) = mask_drop_target
        && from_layer_id != to_layer_id
    {
        let copy = ui.input(|i| i.modifiers.alt);
        intents.push(EditorUiIntent::Command(EditorCommand::TransferLayerMask {
            from_layer_id,
            to_layer_id,
            copy,
        }));
    }

    // Slack between the layer list and the pinned Canvas Background + control row.
    sidebar_spring_reserving(ui, layer_controls_reserve(ui));

    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);

    // Pinned Canvas Background row (Seamless IDE Dock: no nested card border, separated by 1pt
    // hairline, fixed at bottom of Layers panel; 0 tile RAM, non-reorderable)
    let bg_row_resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let bg_vis = doc.canvas_background_visible;
            let bg_color = doc.canvas_background;
            let eye_icon = if bg_vis { Icon::Eye } else { Icon::EyeOff };
            let (vr, vresp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
            paint_icon(
                ui.painter(),
                vr,
                eye_icon,
                if bg_vis {
                    pal.text_primary
                } else {
                    pal.text_muted
                },
            );
            if vresp
                .on_hover_text("Toggle background visibility")
                .clicked()
            {
                intents.push(EditorUiIntent::Command(
                    EditorCommand::SetCanvasBackground {
                        color: bg_color,
                        visible: !bg_vis,
                    },
                ));
            }

            // 22×22 preview swatch (checkerboard when transparent or hidden; solid RGB when active)
            let (swatch_r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            paint_alpha_checkerboard(ui.painter(), swatch_r, 4.0);
            if bg_vis && let Some([r, g, b]) = bg_color {
                ui.painter().rect_filled(
                    swatch_r,
                    CornerRadius::same(2),
                    egui::Color32::from_rgb(r, g, b),
                );
            }
            ui.painter().rect_stroke(
                swatch_r,
                CornerRadius::same(2),
                Stroke::new(1.0, pal.border_strong),
                egui::StrokeKind::Middle,
            );

            ui.label(
                egui::RichText::new("Background")
                    .size(DesignTokens::TEXT_CONTROL)
                    .color(if bg_vis {
                        pal.text_primary
                    } else {
                        pal.text_muted
                    }),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let selected_label = match bg_color {
                    None => "Transparent".to_owned(),
                    Some([255, 255, 255]) => "White".to_owned(),
                    Some([0, 0, 0]) => "Black".to_owned(),
                    Some([r, g, b]) => format!("#{r:02X}{g:02X}{b:02X}"),
                };
                egui::ComboBox::from_id_salt(("canvas-bg-combo", doc.id.0))
                    .width(96.0)
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(bg_color.is_none(), "Transparent")
                            .clicked()
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: None,
                                    visible: true,
                                },
                            ));
                        }
                        if ui
                            .selectable_label(bg_color == Some([255, 255, 255]), "White")
                            .clicked()
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: Some([255, 255, 255]),
                                    visible: true,
                                },
                            ));
                        }
                        if ui
                            .selectable_label(bg_color == Some([0, 0, 0]), "Black")
                            .clicked()
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: Some([0, 0, 0]),
                                    visible: true,
                                },
                            ));
                        }
                        if ui.selectable_label(false, "Custom…").clicked() {
                            intents.push(EditorUiIntent::OpenColorPicker(
                                super::ColorPickerTarget::CanvasBackground,
                            ));
                        }
                    });
            });
        })
        .response;
    if ui.rect_contains_pointer(bg_row_resp.rect) && ui.input(|i| i.pointer.secondary_clicked()) {
        let pos = pointer_pos.unwrap_or(bg_row_resp.rect.center());
        intents.push(EditorUiIntent::OpenLayerContextMenu {
            target: LayerContextTarget::Background,
            pos,
        });
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    let new_layer_menu_id = egui::Id::unique("editor_layers_new_layer_popover");
    let mut new_layer_menu_open: bool = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(new_layer_menu_id).unwrap_or(false));
    let mut add_btn_rect = Rect::NOTHING;

    let toolbar_avail_w = ui.available_width();
    let toolbar_btn_count = 6usize;
    let even_gap = ((toolbar_avail_w - toolbar_btn_count as f32 * TOOLBAR_BTN_SIZE)
        / (toolbar_btn_count - 1) as f32)
        .max(2.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = even_gap;
        let add_r = toolbar_icon_button(
            ui,
            Icon::Plus,
            new_layer_menu_open,
            true,
            "New Layer… (Paint, Vector, Text, Adjustment)",
            TOOLBAR_BTN_SIZE,
        );
        add_btn_rect = add_r.rect;
        push_semantic(
            semantics,
            "btn-layer-add",
            "button",
            "New Layer",
            add_r.rect,
            new_layer_menu_open,
        );
        if add_r.clicked() {
            new_layer_menu_open = !new_layer_menu_open;
        }

        let dup_enabled = active_layer.is_some();
        if toolbar_icon_button(
            ui,
            Icon::Duplicate,
            false,
            dup_enabled,
            "Duplicate Layer",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
            && let Some(l) = active_layer
        {
            intents.push(EditorUiIntent::Command(EditorCommand::DuplicateLayer {
                layer_id: l.id,
            }));
        }

        let mask_enabled = active_layer.is_some();
        let has_mask = active_layer.map(|l| l.has_mask).unwrap_or(false);
        if toolbar_icon_button(
            ui,
            Icon::Mask,
            has_mask,
            mask_enabled,
            if has_mask {
                "Focus Layer Mask"
            } else {
                "Add Layer Mask (Alt: Hide)"
            },
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
            && let Some(l) = active_layer
        {
            if l.has_mask {
                intents.push(EditorUiIntent::Command(EditorCommand::SetLayerEditTarget {
                    layer_id: l.id,
                    target: LayerEditTarget::Mask,
                }));
            } else {
                let alt = ui.input(|i| i.modifiers.alt);
                let mode = if doc.selection.is_some() {
                    if alt {
                        LayerMaskMode::HideSelection
                    } else {
                        LayerMaskMode::RevealSelection
                    }
                } else if alt {
                    LayerMaskMode::HideAll
                } else {
                    LayerMaskMode::RevealAll
                };
                intents.push(EditorUiIntent::Command(EditorCommand::AddLayerMask {
                    layer_id: l.id,
                    mode,
                }));
            }
        }

        let up_enabled = active_layer
            .and_then(|l| doc.layers.iter().position(|x| x.id == l.id))
            .map(|i| i + 1 < doc.layers.len())
            .unwrap_or(false);
        if toolbar_icon_button(
            ui,
            Icon::ArrowUp,
            false,
            up_enabled,
            "Move Layer Up",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
            && let Some(l) = active_layer
            && let Some(i) = doc.layers.iter().position(|x| x.id == l.id)
        {
            intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                layer_id: l.id,
                new_index: i + 1,
            }));
        }

        let down_enabled = active_layer
            .and_then(|l| doc.layers.iter().position(|x| x.id == l.id))
            .map(|i| i > 0)
            .unwrap_or(false);
        if toolbar_icon_button(
            ui,
            Icon::ArrowDown,
            false,
            down_enabled,
            "Move Layer Down",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
            && let Some(l) = active_layer
            && let Some(i) = doc.layers.iter().position(|x| x.id == l.id)
        {
            intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                layer_id: l.id,
                new_index: i.saturating_sub(1),
            }));
        }

        let del_enabled = active_layer.is_some() && doc.layers.len() > 1;
        if toolbar_icon_button(
            ui,
            Icon::Trash,
            false,
            del_enabled,
            "Delete Layer",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
            && let Some(l) = active_layer
        {
            intents.push(EditorUiIntent::Command(EditorCommand::DeleteLayer {
                layer_id: l.id,
            }));
        }
    });

    if new_layer_menu_open {
        let adj_sub = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-all",
                label: "All Adjustments…",
                shortcut: "",
                icon: Some(Icon::Sliders),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-bc",
                label: "Brightness / Contrast…",
                shortcut: "",
                icon: Some(Icon::SunContrast),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-exposure",
                label: "Exposure…",
                shortcut: "",
                icon: Some(Icon::Exposure),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-levels",
                label: "Levels…",
                shortcut: "",
                icon: Some(Icon::Histogram),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-curves",
                label: "Curves…",
                shortcut: "",
                icon: Some(Icon::Curves),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-hsl",
                label: "Hue / Saturation…",
                shortcut: "",
                icon: Some(Icon::ColorTune),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-cb",
                label: "Color Balance…",
                shortcut: "",
                icon: Some(Icon::Sliders),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-vibrance",
                label: "Vibrance…",
                shortcut: "",
                icon: Some(Icon::ColorTune),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-bw",
                label: "Black & White…",
                shortcut: "",
                icon: Some(Icon::SunContrast),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-invert",
                label: "Invert",
                shortcut: "",
                icon: Some(Icon::SunContrast),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-desaturate",
                label: "Desaturate",
                shortcut: "",
                icon: Some(Icon::SunContrast),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-threshold",
                label: "Threshold…",
                shortcut: "",
                icon: Some(Icon::Histogram),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-adj-posterize",
                label: "Posterize…",
                shortcut: "",
                icon: Some(Icon::Mosaic),
                enabled: true,
                active: false,
                danger: false,
            }),
        ];
        let entries = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-paint",
                label: "Paint Layer",
                shortcut: "",
                icon: Some(Icon::Brush),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-paint-opts",
                label: "Paint Layer…",
                shortcut: "Ctrl+Shift+N",
                icon: Some(Icon::Layers),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-vector",
                label: "Vector Layer",
                shortcut: "",
                icon: Some(Icon::Shape),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-text",
                label: "Text Layer",
                shortcut: "T",
                icon: Some(Icon::Text),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "nl-group",
                label: "Layer Group",
                shortcut: "Ctrl+G",
                icon: Some(Icon::FolderOpen),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "nl-adj-sub",
                label: "Adjustment Layer",
                icon: Some(Icon::SunContrast),
                enabled: true,
                items: &adj_sub,
            },
        ];
        let popup_pos = Pos2::new(add_btn_rect.left(), add_btn_rect.bottom() + 2.0);
        let out = popup_menu_with_options(
            ui.ctx(),
            "editor_new_layer_menu",
            popup_pos,
            &entries,
            &mut new_layer_menu_open,
            PopupMenuOptions {
                trigger_rect: Some(add_btn_rect),
                trailing_check: false,
                stay_open_ids: &[],
            },
        );
        if let Some(id) = out.clicked_id.as_deref() {
            match id {
                "nl-paint" => {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                        name: None,
                    }));
                }
                "nl-paint-opts" => intents.push(EditorUiIntent::OpenNewLayerModal),
                "nl-vector" => {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddVectorLayer {
                        name: None,
                    }));
                }
                "nl-text" => {
                    let spec = TextLayerSpec {
                        color: state.fg_color,
                        ..Default::default()
                    };
                    intents.push(EditorUiIntent::AddTextLayer { name: None, spec });
                }
                "nl-group" => {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerGroup {
                        name: None,
                        member_ids: doc.selected_layer_ids.clone(),
                    }));
                }
                "nl-adj-all" | "nl-adj-bc" => {
                    intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                        AdjustmentSpec::BrightnessContrast {
                            brightness: 0.0,
                            contrast: 0.0,
                            use_legacy: false,
                        },
                    ))
                }
                "nl-adj-exposure" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::Exposure {
                        exposure: 0.0,
                        offset: 0.0,
                        gamma: 1.0,
                    },
                )),
                "nl-adj-curves" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::default_curves(),
                )),
                "nl-adj-levels" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::default_levels(),
                )),
                "nl-adj-vibrance" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::Vibrance {
                        vibrance: 0.0,
                        saturation: 0.0,
                    },
                )),
                "nl-adj-desaturate" => intents.push(EditorUiIntent::AddAdjustmentLayer {
                    name: None,
                    spec: AdjustmentSpec::Desaturate,
                }),
                "nl-adj-threshold" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::Threshold { level: 128 },
                )),
                "nl-adj-posterize" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::Posterize { levels: 4 },
                )),
                "nl-adj-hsl" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::HueSaturation {
                        hue: 0.0,
                        saturation: 0.0,
                        lightness: 0.0,
                        colorize: false,
                    },
                )),
                "nl-adj-cb" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::ColorBalance {
                        shadows: [0.0; 3],
                        midtones: [0.0; 3],
                        highlights: [0.0; 3],
                        preserve_luminosity: true,
                    },
                )),
                "nl-adj-bw" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                    AdjustmentSpec::default_black_and_white(),
                )),
                "nl-adj-invert" => intents.push(EditorUiIntent::AddAdjustmentLayer {
                    name: None,
                    spec: AdjustmentSpec::Invert,
                }),
                _ => {}
            }
        }
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(new_layer_menu_id, new_layer_menu_open));
}

fn ensure_layer_thumb_texture<'a>(
    ctx: &egui::Context,
    doc_store: &SharedDocumentStore,
    thumbs: &'a mut LayerThumbTextureMap,
    doc_id: DocumentId,
    layer_id: LayerId,
    thumb_revision: u64,
) -> Option<&'a TextureHandle> {
    let key = (doc_id, layer_id);
    let needs_refresh = thumbs
        .get(&key)
        .map(|(rev, _)| *rev != thumb_revision)
        .unwrap_or(true);
    if needs_refresh {
        let cached = fetch_layer_thumbnail(doc_store, doc_id, layer_id)?;
        let img = ColorImage::from_rgba_unmultiplied(
            [cached.size as usize, cached.size as usize],
            &cached.rgba8,
        );
        let tex = ctx.load_texture(
            format!("layer-thumb-{}-{}", doc_id.0, layer_id.0),
            img,
            TextureOptions::LINEAR,
        );
        thumbs.insert(key, (cached.revision, tex));
    }
    thumbs.get(&key).map(|(_, t)| t)
}

fn ensure_layer_mask_thumb_texture<'a>(
    ctx: &egui::Context,
    doc_store: &SharedDocumentStore,
    thumbs: &'a mut LayerThumbTextureMap,
    doc_id: DocumentId,
    layer_id: LayerId,
    mask_thumb_revision: u64,
) -> Option<&'a TextureHandle> {
    let key = (doc_id, layer_id);
    let needs_refresh = thumbs
        .get(&key)
        .map(|(rev, _)| *rev != mask_thumb_revision)
        .unwrap_or(true);
    if needs_refresh {
        let cached = fetch_layer_mask_thumbnail(doc_store, doc_id, layer_id)?;
        let img = ColorImage::from_rgba_unmultiplied(
            [cached.size as usize, cached.size as usize],
            &cached.rgba8,
        );
        let tex = ctx.load_texture(
            format!("layer-mask-thumb-{}-{}", doc_id.0, layer_id.0),
            img,
            TextureOptions::LINEAR,
        );
        thumbs.insert(key, (cached.revision, tex));
    }
    thumbs.get(&key).map(|(_, t)| t)
}

fn paint_chain_link_icon(painter: &egui::Painter, rect: Rect, linked: bool, color: egui::Color32) {
    let stroke = Stroke::new(1.3, color);
    let c = rect.center();
    if linked {
        let left_r = Rect::from_center_size(Pos2::new(c.x - 2.2, c.y), Vec2::new(5.5, 4.0));
        let right_r = Rect::from_center_size(Pos2::new(c.x + 2.2, c.y), Vec2::new(5.5, 4.0));
        painter.rect_stroke(
            left_r,
            CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Middle,
        );
        painter.rect_stroke(
            right_r,
            CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Middle,
        );
    } else {
        let left_r = Rect::from_center_size(Pos2::new(c.x - 3.6, c.y), Vec2::new(4.2, 3.6));
        let right_r = Rect::from_center_size(Pos2::new(c.x + 3.6, c.y), Vec2::new(4.2, 3.6));
        painter.rect_stroke(
            left_r,
            CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Middle,
        );
        painter.rect_stroke(
            right_r,
            CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Middle,
        );
    }
}

fn select_layer_click(
    ui: &Ui,
    doc: &DocumentSummary,
    layer_id: LayerId,
    intents: &mut Vec<EditorUiIntent>,
) {
    let (ctrl, shift) = ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
    let mut ids = if shift
        && let Some(anchor_id) = doc.active_layer_id
        && let Some(a_idx) = doc.layers.iter().position(|l| l.id == anchor_id)
        && let Some(b_idx) = doc.layers.iter().position(|l| l.id == layer_id)
    {
        let (lo, hi) = if a_idx <= b_idx {
            (a_idx, b_idx)
        } else {
            (b_idx, a_idx)
        };
        doc.layers[lo..=hi].iter().map(|l| l.id).collect()
    } else if ctrl {
        let mut cur = doc.selected_layer_ids.clone();
        if let Some(pos) = cur.iter().position(|&id| id == layer_id) {
            if cur.len() > 1 {
                cur.remove(pos);
            }
        } else {
            cur.push(layer_id);
        }
        cur
    } else {
        vec![layer_id]
    };
    if ids.is_empty() {
        ids.push(layer_id);
    }
    intents.push(EditorUiIntent::Command(EditorCommand::SelectLayers {
        layer_ids: ids,
        active_layer_id: Some(layer_id),
    }));
}

fn render_history_body(
    ui: &mut Ui,
    state: &EditorState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        sidebar_spring(ui);
        return;
    };

    ui.horizontal(|ui| {
        if toolbar_icon_button(
            ui,
            Icon::Undo,
            false,
            doc.can_undo,
            "Undo (Ctrl+Z)",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
        {
            intents.push(EditorUiIntent::Command(EditorCommand::Undo));
        }
        if toolbar_icon_button(
            ui,
            Icon::Redo,
            false,
            doc.can_redo,
            "Redo (Ctrl+Shift+Z)",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
        {
            intents.push(EditorUiIntent::Command(EditorCommand::Redo));
        }
        if toolbar_icon_button(
            ui,
            Icon::Refresh,
            false,
            doc.can_undo,
            "Reset to Original",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
        {
            intents.push(EditorUiIntent::Command(EditorCommand::JumpHistory {
                index: 0,
            }));
        }
        ui.label(
            egui::RichText::new(format!(
                "{} step{}",
                doc.history.len().saturating_sub(1),
                if doc.history.len().saturating_sub(1) == 1 {
                    ""
                } else {
                    "s"
                }
            ))
            .size(DesignTokens::TEXT_CAPTION)
            .color(pal.text_muted),
        );
    });
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .id_salt("editor_history_scroll")
        .auto_shrink([false, true])
        .max_height(ui.available_height().max(120.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for entry in &doc.history {
                let display_label = if entry.index == 0 {
                    if entry.label.eq_ignore_ascii_case("Original") {
                        "Original".to_owned()
                    } else {
                        format!("Original · {}", entry.label)
                    }
                } else {
                    entry.label.clone()
                };
                let bg = if entry.is_current {
                    pal.bg_selected
                } else {
                    egui::Color32::TRANSPARENT
                };
                let resp = Frame::new()
                    .fill(bg)
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let lbl_w = ui.available_width().max(40.0);
                        ui.horizontal(|ui| {
                            let mut rt = egui::RichText::new(&display_label)
                                .size(DesignTokens::TEXT_CAPTION)
                                .color(if entry.is_current {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                });
                            if entry.index == 0 {
                                rt = rt.strong();
                            }
                            truncated_label(ui, rt, lbl_w);
                        });
                    })
                    .response
                    .interact(Sense::click());
                push_semantic(
                    semantics,
                    if entry.index == 0 {
                        "history-step-original".to_owned()
                    } else {
                        format!("history-step-{}", entry.index)
                    },
                    "listitem",
                    &display_label,
                    resp.rect,
                    entry.is_current,
                );
                if resp.clicked() && !entry.is_current {
                    intents.push(EditorUiIntent::Command(EditorCommand::JumpHistory {
                        index: entry.index,
                    }));
                }
                if entry.index == 0 && doc.history.len() > 1 {
                    ui.separator();
                }
            }
        });

    // Few entries -> the list shrinks to content and this spring takes the remainder; many
    // entries -> the list scrolls and the spring collapses to zero.
    sidebar_spring(ui);
}

fn render_object_select_options(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    options: &mut ObjectSelectOptions,
    canvas: &mut VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    canvas.object_mode = options.mode;
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    };
    let layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
    let items: Vec<VectorItem> = layer
        .filter(|l| l.kind == LayerKind::Vector)
        .and_then(|layer| {
            doc_store.read().ok().and_then(|guard| {
                guard
                    .get(doc.id)
                    .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer.id))
                    .and_then(|l| l.vector_data())
                    .map(|v| v.items.clone())
            })
        })
        .unwrap_or_default();
    let can_edit = layer.is_some_and(|l| l.kind == LayerKind::Vector && !l.locked);
    let selected_ids: Vec<editor_protocol::VectorItemId> = selected_vector_refs(canvas)
        .into_iter()
        .filter(|(lid, _)| layer.is_some_and(|l| *lid == l.id))
        .map(|(_, item_id)| item_id)
        .collect();
    let selected_count = canvas.selected_objects.len();

    // Selection mode + quick actions.
    let mode_idx = match options.mode {
        ObjectSelectMode::Replace => 0,
        ObjectSelectMode::Add => 1,
        ObjectSelectMode::Subtract => 2,
    };
    let mode_out = segmented_control_sized(
        ui,
        &[
            SegmentOption {
                id: "obj-new",
                label: "New",
                icon: None,
                tooltip: "Replace selection",
            },
            SegmentOption {
                id: "obj-add",
                label: "Add",
                icon: None,
                tooltip: "Add to selection (Shift)",
            },
            SegmentOption {
                id: "obj-sub",
                label: "Sub",
                icon: None,
                tooltip: "Subtract from selection (Alt)",
            },
        ],
        mode_idx,
        ui.available_width().max(120.0),
        DesignTokens::CONTROL_HEIGHT,
    );
    if let Some(idx) = mode_out.clicked_index {
        options.mode = match idx {
            1 => ObjectSelectMode::Add,
            2 => ObjectSelectMode::Subtract,
            _ => ObjectSelectMode::Replace,
        };
        canvas.object_mode = options.mode;
    }

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{selected_count} selected"))
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        let can_select_all = can_edit && !items.is_empty();
        let all = button(
            ui,
            "Select All",
            Some(Icon::SelectRect),
            ButtonVariant::Secondary,
            can_select_all,
        );
        push_semantic(
            semantics,
            "btn-object-select-all",
            "button",
            "Select All",
            all.rect,
            can_select_all,
        );
        if all.clicked() && can_select_all {
            set_selected_vector_items(
                canvas,
                doc.id,
                layer.unwrap().id,
                items.iter().map(|it| it.id).collect(),
            );
        }
        let can_clear = !canvas.selected_objects.is_empty();
        let clear = button(
            ui,
            "Deselect",
            Some(Icon::Close),
            ButtonVariant::Secondary,
            can_clear,
        );
        push_semantic(
            semantics,
            "btn-object-deselect",
            "button",
            "Deselect",
            clear.rect,
            can_clear,
        );
        if clear.clicked() {
            clear_vector_selection(canvas);
        }
    });

    // Align reference dropdown (object-level).
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Align To")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        let label = match options.reference {
            editor_protocol::ObjectAlignReference::Auto => "Auto",
            editor_protocol::ObjectAlignReference::Canvas => "Canvas",
            editor_protocol::ObjectAlignReference::Selection => "Selection",
            editor_protocol::ObjectAlignReference::KeyObject { .. } => "Key Object",
        };
        ComboBox::from_id_salt("object_align_ref")
            .width(ui.available_width().max(90.0))
            .selected_text(label)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut options.reference,
                    editor_protocol::ObjectAlignReference::Auto,
                    "Auto",
                );
                ui.selectable_value(
                    &mut options.reference,
                    editor_protocol::ObjectAlignReference::Canvas,
                    "Canvas",
                );
                ui.add_enabled_ui(doc.selection.is_some(), |ui| {
                    ui.selectable_value(
                        &mut options.reference,
                        editor_protocol::ObjectAlignReference::Selection,
                        "Selection",
                    );
                });
                ui.add_enabled_ui(selected_count >= 2, |ui| {
                    ui.selectable_value(
                        &mut options.reference,
                        editor_protocol::ObjectAlignReference::KeyObject {
                            item_id: VectorItemId(0),
                        },
                        "Key Object",
                    );
                });
            });
    });
    if let editor_protocol::ObjectAlignReference::KeyObject { item_id } = &mut options.reference
        && selected_count >= 2
    {
        let ids: Vec<VectorItemId> = selected_ids.clone();
        let current = ids.iter().position(|id| id == item_id).unwrap_or(0);
        let names: Vec<String> = ids.iter().map(|id| format!("#{}", id.0)).collect();
        ComboBox::from_id_salt("object_key_item")
            .width(ui.available_width().max(90.0))
            .selected_text(
                names
                    .get(current)
                    .cloned()
                    .unwrap_or_else(|| "#0".to_owned()),
            )
            .show_ui(ui, |ui| {
                for (idx, id) in ids.iter().enumerate() {
                    if ui.selectable_label(idx == current, &names[idx]).clicked() {
                        *item_id = *id;
                    }
                }
            });
    }
    let reference = options.reference;

    let can_align = can_edit
        && selected_count >= 1
        && (selected_count >= 2
            || matches!(
                reference,
                editor_protocol::ObjectAlignReference::Canvas
                    | editor_protocol::ObjectAlignReference::Selection
            ));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (id, icon, tip, kind) in [
            ("left", Icon::AlignLeft, "Align Left Edges", AlignKind::Left),
            (
                "center-x",
                Icon::AlignCenterH,
                "Align Horizontal Centers",
                AlignKind::CenterX,
            ),
            (
                "right",
                Icon::AlignRight,
                "Align Right Edges",
                AlignKind::Right,
            ),
            ("top", Icon::AlignTop, "Align Top Edges", AlignKind::Top),
            (
                "center-y",
                Icon::AlignCenterV,
                "Align Vertical Centers",
                AlignKind::CenterY,
            ),
            (
                "bottom",
                Icon::AlignBottom,
                "Align Bottom Edges",
                AlignKind::Bottom,
            ),
        ] {
            let resp = toolbar_icon_button(ui, icon, false, can_align, tip, TOOLBAR_BTN_SIZE);
            push_semantic(
                semantics,
                format!("btn-object-align-{id}"),
                "button",
                tip,
                resp.rect,
                can_align,
            );
            if resp.clicked() && can_align {
                let targets = align_selected_objects(doc, doc_store, canvas, kind, reference);
                if !targets.is_empty() {
                    intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                        targets,
                        gesture_id: Some(format!("align-{}", kind.label())),
                    }));
                }
            }
        }
    });
    let can_dist = can_edit
        && if options.use_fixed_gap {
            selected_count >= 2
        } else {
            selected_count >= 3
        };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (icon, tip, axis, enabled) in [
            (
                Icon::DistributeH,
                "Distribute Horizontal Spacing",
                AlignAxis::Horizontal,
                can_dist,
            ),
            (
                Icon::DistributeV,
                "Distribute Vertical Spacing",
                AlignAxis::Vertical,
                can_dist,
            ),
        ] {
            let resp =
                toolbar_icon_button(ui, icon, false, enabled && can_dist, tip, TOOLBAR_BTN_SIZE);
            push_semantic(
                semantics,
                format!("btn-object-distribute-{axis:?}"),
                "button",
                tip,
                resp.rect,
                enabled && can_dist,
            );
            if resp.clicked() && enabled && can_dist {
                let targets = distribute_selected_objects_spacing(
                    doc,
                    doc_store,
                    canvas,
                    axis,
                    options.use_fixed_gap.then_some(options.gap_px),
                );
                if !targets.is_empty() {
                    intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                        targets,
                        gesture_id: Some(format!("distribute-{:?}", axis)),
                    }));
                }
            }
        }
        ui.checkbox(&mut options.use_fixed_gap, "Gap");
        ui.add_enabled(
            options.use_fixed_gap,
            egui::DragValue::new(&mut options.gap_px)
                .range(-500..=2000)
                .suffix(" px"),
        );
    });
}

/// Dedicated Align & Distribute panel hosted in the independent `Align` dock tab.
/// Automatically targets selected canvas objects (cross-layer Raster/Vector/Text) when present,
/// or selected/active layers otherwise.
#[allow(clippy::too_many_arguments)]
fn render_align_panel(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    align_opts: &mut AlignToolOptions,
    object_opts: &mut ObjectSelectOptions,
    vector_canvas: &VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    };

    let row_w = ui.available_width().max(170.0);
    let label_w = 56.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(100.0);

    let obj_count = vector_canvas.selected_objects.len();
    let use_objects = obj_count > 0;
    let active_layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));

    // Align To reference dropdown (synced cleanly between object & layer modes)
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Align To")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        if use_objects {
            let ref_label = match object_opts.reference {
                editor_protocol::ObjectAlignReference::Auto => "Auto",
                editor_protocol::ObjectAlignReference::Canvas => "Canvas",
                editor_protocol::ObjectAlignReference::Selection => "Selection",
                editor_protocol::ObjectAlignReference::KeyObject { .. } => "Key Object",
            };
            ComboBox::from_id_salt("align_panel_obj_ref")
                .width(ctrl_w)
                .selected_text(ref_label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut object_opts.reference,
                        editor_protocol::ObjectAlignReference::Auto,
                        "Auto",
                    );
                    ui.selectable_value(
                        &mut object_opts.reference,
                        editor_protocol::ObjectAlignReference::Canvas,
                        "Canvas",
                    );
                    ui.add_enabled_ui(doc.selection.is_some(), |ui| {
                        ui.selectable_value(
                            &mut object_opts.reference,
                            editor_protocol::ObjectAlignReference::Selection,
                            "Selection",
                        );
                    });
                    ui.add_enabled_ui(obj_count >= 2, |ui| {
                        ui.selectable_value(
                            &mut object_opts.reference,
                            editor_protocol::ObjectAlignReference::KeyObject {
                                item_id: VectorItemId(0),
                            },
                            "Key Object",
                        );
                    });
                });
        } else {
            let ref_label = match align_opts.reference {
                AlignReference::Auto => "Auto",
                AlignReference::Canvas => "Canvas",
                AlignReference::Selection => "Selection",
                AlignReference::KeyObject { .. } => "Key Object",
            };
            ComboBox::from_id_salt("align_panel_layer_ref")
                .width(ctrl_w)
                .selected_text(ref_label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut align_opts.reference, AlignReference::Auto, "Auto");
                    ui.selectable_value(
                        &mut align_opts.reference,
                        AlignReference::Canvas,
                        "Canvas",
                    );
                    ui.add_enabled_ui(doc.selection.is_some(), |ui| {
                        ui.selectable_value(
                            &mut align_opts.reference,
                            AlignReference::Selection,
                            "Selection",
                        );
                    });
                });
        }
    });

    // Align buttons (6 crisp edges/centers)
    let can_align = if use_objects {
        obj_count >= 2
            || matches!(
                object_opts.reference,
                editor_protocol::ObjectAlignReference::Auto
                    | editor_protocol::ObjectAlignReference::Canvas
                    | editor_protocol::ObjectAlignReference::Selection
            )
    } else {
        active_layer.is_some_and(|l| !l.locked && l.bounds_px.is_some())
            || doc.selected_layer_ids.len() >= 2
    };

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = 3.0;
        for (id, icon, tip, kind) in [
            ("left", Icon::AlignLeft, "Align Left Edges", AlignKind::Left),
            (
                "center-x",
                Icon::AlignCenterH,
                "Align Horizontal Centers",
                AlignKind::CenterX,
            ),
            (
                "right",
                Icon::AlignRight,
                "Align Right Edges",
                AlignKind::Right,
            ),
            ("top", Icon::AlignTop, "Align Top Edges", AlignKind::Top),
            (
                "center-y",
                Icon::AlignCenterV,
                "Align Vertical Centers",
                AlignKind::CenterY,
            ),
            (
                "bottom",
                Icon::AlignBottom,
                "Align Bottom Edges",
                AlignKind::Bottom,
            ),
        ] {
            let resp = toolbar_icon_button(ui, icon, false, can_align, tip, TOOLBAR_BTN_SIZE);
            push_semantic(
                semantics,
                format!("btn-align-panel-{id}"),
                "button",
                tip,
                resp.rect,
                false,
            );
            if resp.clicked() && can_align {
                if use_objects {
                    let targets = align_selected_objects(
                        doc,
                        doc_store,
                        vector_canvas,
                        kind,
                        object_opts.reference,
                    );
                    if !targets.is_empty() {
                        intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                            targets,
                            gesture_id: Some(format!("align-{}", kind.label())),
                        }));
                    }
                } else {
                    intents.push(EditorUiIntent::AlignLayers {
                        kind,
                        reference: align_opts.reference,
                    });
                }
            }
        }
    });

    ui.separator();

    // Distribute Spacing section
    let use_fixed_gap = if use_objects {
        object_opts.use_fixed_gap
    } else {
        align_opts.use_fixed_gap
    };
    let can_dist = if use_objects {
        if use_fixed_gap {
            obj_count >= 2
        } else {
            obj_count >= 3
        }
    } else if use_fixed_gap {
        doc.selected_layer_ids.len() >= 2
    } else {
        doc.selected_layer_ids.len() >= 3
    };

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Distribute")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        for (id, icon, tip, axis) in [
            (
                "h",
                Icon::DistributeH,
                "Distribute Horizontal Spacing",
                AlignAxis::Horizontal,
            ),
            (
                "v",
                Icon::DistributeV,
                "Distribute Vertical Spacing",
                AlignAxis::Vertical,
            ),
        ] {
            let resp = toolbar_icon_button(ui, icon, false, can_dist, tip, TOOLBAR_BTN_SIZE);
            push_semantic(
                semantics,
                format!("btn-align-panel-dist-{id}"),
                "button",
                tip,
                resp.rect,
                false,
            );
            if resp.clicked() && can_dist {
                if use_objects {
                    let targets = distribute_selected_objects_spacing(
                        doc,
                        doc_store,
                        vector_canvas,
                        axis,
                        object_opts.use_fixed_gap.then_some(object_opts.gap_px),
                    );
                    if !targets.is_empty() {
                        intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                            targets,
                            gesture_id: Some(format!("distribute-{axis:?}")),
                        }));
                    }
                } else {
                    intents.push(EditorUiIntent::DistributeLayerSpacing {
                        axis,
                        gap_px: align_opts.use_fixed_gap.then_some(align_opts.gap_px),
                    });
                }
            }
        }
    });

    let mut fixed_gap_flag = use_fixed_gap;
    setting_toggle_row(ui, "Fixed Gap", &mut fixed_gap_flag, "Use fixed spacing");
    if use_objects {
        object_opts.use_fixed_gap = fixed_gap_flag;
    } else {
        align_opts.use_fixed_gap = fixed_gap_flag;
    }

    if fixed_gap_flag {
        let mut gap_f = if use_objects {
            object_opts.gap_px as f32
        } else {
            align_opts.gap_px as f32
        };
        if labeled_scrubber(
            ui,
            &mut gap_f,
            &ScrubberSpec {
                id_salt: "align_panel_gap_px",
                label: "Gap",
                min: -500.0,
                max: 2000.0,
                default_value: 0.0,
                step: 1.0,
                decimals: 0,
                suffix: " px",
            },
        )
        .changed()
        {
            let v = gap_f.round() as i32;
            if use_objects {
                object_opts.gap_px = v;
            } else {
                align_opts.gap_px = v;
            }
        }
    }

    // Numeric Position X / Y for single active layer
    if !use_objects
        && let Some(layer) = active_layer
        && let Some([x0, y0, x1, y1]) = layer.bounds_px
    {
        ui.separator();
        let mut nx = x0;
        let mut ny = y0;
        let half_w = ((ctrl_w - gap) * 0.5).max(46.0);
        ui.horizontal(|ui| {
            ui.set_min_width(row_w);
            ui.set_max_width(row_w);
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_sized(
                Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
                egui::Label::new(
                    egui::RichText::new("Position")
                        .small()
                        .color(pal.text_secondary),
                ),
            );
            let rx = ui.add_enabled(
                !layer.locked,
                egui::DragValue::new(&mut nx)
                    .speed(1.0)
                    .prefix("X ")
                    .suffix(" px"),
            );
            let ry = ui.add_enabled(
                !layer.locked,
                egui::DragValue::new(&mut ny)
                    .speed(1.0)
                    .prefix("Y ")
                    .suffix(" px"),
            );
            let _ = half_w;
            if (rx.changed() || ry.changed()) && (nx != x0 || ny != y0) {
                intents.push(EditorUiIntent::SetLayerPosition {
                    layer_id: layer.id,
                    x: nx,
                    y: ny,
                    anchor_x: 0.0,
                    anchor_y: 0.0,
                });
            }
        });
        ui.horizontal(|ui| {
            ui.set_min_width(row_w);
            ui.set_max_width(row_w);
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_sized(
                Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
                egui::Label::new(
                    egui::RichText::new("Size")
                        .small()
                        .color(pal.text_secondary),
                ),
            );
            ui.label(
                egui::RichText::new(format!("{} × {} px", x1 - x0, y1 - y0))
                    .small()
                    .color(pal.text_muted),
            );
        });
    }
}

fn render_move_align_options(
    ui: &mut Ui,
    state: &EditorState,
    align_opts: &mut AlignToolOptions,
    intents: &mut Vec<EditorUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        ui.label(
            egui::RichText::new("No active document")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    };
    let active_layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
    let can_align = active_layer.is_some_and(|l| !l.locked && l.bounds_px.is_some())
        || doc.selected_layer_ids.len() >= 2;
    let can_dist = doc.selected_layer_ids.len() >= 3
        || (align_opts.use_fixed_gap && doc.selected_layer_ids.len() >= 2);

    // Align To reference dropdown
    let ref_label = match align_opts.reference {
        AlignReference::Auto => "Auto",
        AlignReference::Canvas => "Canvas",
        AlignReference::Selection => "Selection",
        AlignReference::KeyObject { .. } => "Key Object",
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Align To")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_secondary),
        );
        ComboBox::from_id_salt("move_align_ref")
            .width((ui.available_width()).max(90.0))
            .selected_text(ref_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut align_opts.reference, AlignReference::Auto, "Auto");
                ui.selectable_value(&mut align_opts.reference, AlignReference::Canvas, "Canvas");
                ui.add_enabled_ui(doc.selection.is_some(), |ui| {
                    ui.selectable_value(
                        &mut align_opts.reference,
                        AlignReference::Selection,
                        "Selection",
                    );
                });
            });
    });

    // 6 Align icon buttons (single crisp row) + 2 Distribute Spacing icon buttons
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (icon, tip, kind) in [
            (Icon::AlignLeft, "Align Left Edges", AlignKind::Left),
            (
                Icon::AlignCenterH,
                "Align Horizontal Centers",
                AlignKind::CenterX,
            ),
            (Icon::AlignRight, "Align Right Edges", AlignKind::Right),
            (Icon::AlignTop, "Align Top Edges", AlignKind::Top),
            (
                Icon::AlignCenterV,
                "Align Vertical Centers",
                AlignKind::CenterY,
            ),
            (Icon::AlignBottom, "Align Bottom Edges", AlignKind::Bottom),
        ] {
            if toolbar_icon_button(ui, icon, false, can_align, tip, TOOLBAR_BTN_SIZE).clicked() {
                intents.push(EditorUiIntent::AlignLayers {
                    kind,
                    reference: align_opts.reference,
                });
            }
        }
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if toolbar_icon_button(
            ui,
            Icon::DistributeH,
            false,
            can_dist,
            "Distribute Horizontal Spacing",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
        {
            intents.push(EditorUiIntent::DistributeLayerSpacing {
                axis: AlignAxis::Horizontal,
                gap_px: align_opts.use_fixed_gap.then_some(align_opts.gap_px),
            });
        }
        if toolbar_icon_button(
            ui,
            Icon::DistributeV,
            false,
            can_dist,
            "Distribute Vertical Spacing",
            TOOLBAR_BTN_SIZE,
        )
        .clicked()
        {
            intents.push(EditorUiIntent::DistributeLayerSpacing {
                axis: AlignAxis::Vertical,
                gap_px: align_opts.use_fixed_gap.then_some(align_opts.gap_px),
            });
        }
        ui.checkbox(&mut align_opts.use_fixed_gap, "Gap");
        ui.add_enabled(
            align_opts.use_fixed_gap,
            egui::DragValue::new(&mut align_opts.gap_px)
                .range(-500..=2000)
                .suffix(" px"),
        );
    });

    ui.separator();

    // Numeric Position X / Y / W / H
    if let Some(layer) = active_layer {
        if let Some([x0, y0, x1, y1]) = layer.bounds_px {
            let mut nx = x0;
            let mut ny = y0;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("X").small().color(pal.text_secondary));
                let rx = ui.add_enabled(
                    !layer.locked,
                    egui::DragValue::new(&mut nx).speed(1.0).suffix(" px"),
                );
                ui.label(egui::RichText::new("Y").small().color(pal.text_secondary));
                let ry = ui.add_enabled(
                    !layer.locked,
                    egui::DragValue::new(&mut ny).speed(1.0).suffix(" px"),
                );
                if (rx.changed() || ry.changed()) && (nx != x0 || ny != y0) {
                    intents.push(EditorUiIntent::SetLayerPosition {
                        layer_id: layer.id,
                        anchor_x: 0.0,
                        anchor_y: 0.0,
                        x: nx,
                        y: ny,
                    });
                }
            });
            ui.label(
                egui::RichText::new(format!("Size: {} × {} px", x1 - x0, y1 - y0))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_align, egui::Button::new("Center Canvas"))
                .clicked()
            {
                intents.push(EditorUiIntent::AlignLayers {
                    kind: AlignKind::CenterX,
                    reference: AlignReference::Canvas,
                });
                intents.push(EditorUiIntent::AlignLayers {
                    kind: AlignKind::CenterY,
                    reference: AlignReference::Canvas,
                });
            }
            if ui
                .add_enabled(!layer.locked, egui::Button::new("Reset Offset"))
                .clicked()
            {
                intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                    layer_id: layer.id,
                    offset_x: 0,
                    offset_y: 0,
                    gesture_id: None,
                }));
            }
        });
    }
}

fn render_paint_bucket_options(ui: &mut Ui, opts: &mut FillToolOptions) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);

    let mut tol = f32::from(opts.tolerance);
    if labeled_scrubber(
        ui,
        &mut tol,
        &ScrubberSpec {
            id_salt: "fill_tolerance",
            label: "Tolerance",
            min: 0.0,
            max: 255.0,
            default_value: 24.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed()
    {
        opts.tolerance = tol.round().clamp(0.0, 255.0) as u8;
    }

    let mut op_pct = opts.opacity * 100.0;
    if labeled_scrubber(
        ui,
        &mut op_pct,
        &ScrubberSpec {
            id_salt: "fill_opacity",
            label: "Opacity",
            min: 1.0,
            max: 100.0,
            default_value: 100.0,
            step: 1.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        opts.opacity = (op_pct / 100.0).clamp(0.01, 1.0);
    }

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Blend")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("fill_blend_mode")
            .width(ctrl_w)
            .selected_text(opts.blend_mode.label())
            .show_ui(ui, |ui| {
                for m in BlendMode::ALL {
                    ui.selectable_value(&mut opts.blend_mode, m, m.label());
                }
            });
    });

    setting_toggle_row(
        ui,
        "Contiguous",
        &mut opts.contiguous,
        "Fill only connected matching pixels",
    );
    setting_toggle_row(
        ui,
        "All Layers",
        &mut opts.sample_all_layers,
        "Sample colors across all visible layers",
    );
}

fn render_gradient_options(
    ui: &mut Ui,
    state: &EditorState,
    opts: &mut GradientToolOptions,
    draft: &Option<GradientDraftState>,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);
    let fg = state.fg_color;
    let bg = state.bg_color;

    // 1. Preset dropdown (8 legacy presets + Custom)
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Preset")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("grad_preset_combo")
            .width(ctrl_w)
            .selected_text(opts.preset.label())
            .show_ui(ui, |ui| {
                for p in GradientPresetKind::PRESETS {
                    if ui.selectable_label(opts.preset == p, p.label()).clicked() {
                        opts.apply_preset(p, fg, bg);
                    }
                }
            });
    });

    // 2. Interactive Gradient Ramp Bar (click bar to add stop, drag stop circles to move)
    let raw_stops = opts.effective_stops(fg, bg);
    let sel_idx = opts.selected_stop.min(raw_stops.len().saturating_sub(1));
    let ramp = editor_core::normalize_gradient_ramp(&raw_stops);
    let (bar_outer, bar_resp) =
        ui.allocate_exact_size(Vec2::new(row_w, 36.0), Sense::click_and_drag());
    let bar_rect = Rect::from_min_max(
        egui::pos2(bar_outer.left() + 6.0, bar_outer.top() + 2.0),
        egui::pos2(bar_outer.right() - 6.0, bar_outer.top() + 22.0),
    );
    paint_alpha_checkerboard(ui.painter(), bar_rect, 5.0);
    let slices = (bar_rect.width() as usize).clamp(32, 96);
    let step_w = bar_rect.width() / slices as f32;
    for i in 0..slices {
        let t = (i as f32 + 0.5) / slices as f32;
        let (rgb, a) = editor_core::sample_gradient_ramp(&ramp, t, opts.reverse);
        let col = Color32::from_rgba_unmultiplied(
            rgb[0].round().clamp(0.0, 255.0) as u8,
            rgb[1].round().clamp(0.0, 255.0) as u8,
            rgb[2].round().clamp(0.0, 255.0) as u8,
            (a * 255.0).round().clamp(0.0, 255.0) as u8,
        );
        ui.painter().rect_filled(
            Rect::from_min_max(
                egui::pos2(bar_rect.left() + i as f32 * step_w, bar_rect.top()),
                egui::pos2(
                    (bar_rect.left() + (i + 1) as f32 * step_w + 0.5).min(bar_rect.right()),
                    bar_rect.bottom(),
                ),
            ),
            CornerRadius::ZERO,
            col,
        );
    }
    ui.painter().rect_stroke(
        bar_rect,
        CornerRadius::same(2),
        Stroke::new(1.0, pal.border_strong),
        egui::StrokeKind::Outside,
    );

    let stop_y = bar_rect.bottom() + 8.0;
    for (idx, s) in raw_stops.iter().enumerate() {
        let cx = bar_rect.left() + (s.pos as f32).clamp(0.0, 1.0) * bar_rect.width();
        let center = egui::pos2(cx, stop_y);
        let fill = Color32::from_rgb(s.color[0], s.color[1], s.color[2]);
        ui.painter().circle_filled(center, 5.0, fill);
        ui.painter().circle_stroke(
            center,
            5.0,
            Stroke::new(
                if idx == sel_idx { 2.0 } else { 1.0 },
                if idx == sel_idx {
                    pal.accent
                } else {
                    pal.border_strong
                },
            ),
        );
    }

    let drag_stop_id = ui.make_persistent_id("grad_bar_dragging_stop");
    if (bar_resp.drag_started() || bar_resp.clicked())
        && let Some(pos) = bar_resp.interact_pointer_pos()
    {
        let mut hit_stop = None;
        if pos.y >= bar_rect.bottom() - 2.0 {
            for (idx, s) in raw_stops.iter().enumerate() {
                let cx = bar_rect.left() + (s.pos as f32).clamp(0.0, 1.0) * bar_rect.width();
                if (pos.x - cx).abs() <= 9.0 {
                    hit_stop = Some(idx);
                    break;
                }
            }
        }
        if let Some(idx) = hit_stop {
            opts.selected_stop = idx;
            if bar_resp.drag_started() {
                ui.ctx().data_mut(|d| d.insert_temp(drag_stop_id, idx));
            }
        } else if bar_resp.clicked() {
            let norm =
                f64::from(((pos.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 1.0));
            opts.add_stop_at(norm, fg, bg);
        }
    }
    if bar_resp.dragged()
        && let Some(idx) = ui.ctx().data(|d| d.get_temp::<usize>(drag_stop_id))
        && let Some(pos) = bar_resp.interact_pointer_pos()
    {
        opts.ensure_custom_stops(fg, bg);
        if let Some(stop) = opts.stops.get_mut(idx) {
            stop.pos =
                f64::from(((pos.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 1.0));
            opts.selected_stop = idx;
        }
    }
    if bar_resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove_temp::<usize>(drag_stop_id));
    }

    // 3. Selected stop controls: Color Swatch | Alpha | FG | + | Delete
    let cur_stops = opts.effective_stops(fg, bg);
    let sel_idx = opts.selected_stop.min(cur_stops.len().saturating_sub(1));
    let cur_stop = cur_stops
        .get(sel_idx)
        .copied()
        .unwrap_or(editor_protocol::GradientStop {
            pos: 0.0,
            color: [fg[0], fg[1], fg[2]],
            alpha: 1.0,
        });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (sw_rect, sw_resp) = ui.allocate_exact_size(Vec2::new(26.0, 22.0), Sense::click());
        paint_alpha_checkerboard(ui.painter(), sw_rect, 4.0);
        ui.painter().rect_filled(
            sw_rect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(
                cur_stop.color[0],
                cur_stop.color[1],
                cur_stop.color[2],
                (cur_stop.alpha * 255.0).round().clamp(0.0, 255.0) as u8,
            ),
        );
        ui.painter().rect_stroke(
            sw_rect,
            CornerRadius::same(3),
            Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        if sw_resp.on_hover_text("Pick stop color").clicked() {
            opts.ensure_custom_stops(fg, bg);
            intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::GradientStop(sel_idx),
            ));
        }

        let alpha_lbl = if cur_stop.alpha < 0.5 {
            "α 0%"
        } else {
            "α 100%"
        };
        if button(ui, alpha_lbl, None, ButtonVariant::Secondary, true).clicked() {
            opts.ensure_custom_stops(fg, bg);
            if let Some(s) = opts.stops.get_mut(sel_idx) {
                s.alpha = if s.alpha < 0.5 { 1.0 } else { 0.0 };
            }
        }
        if button(ui, "FG", None, ButtonVariant::Secondary, true).clicked() {
            opts.ensure_custom_stops(fg, bg);
            if let Some(s) = opts.stops.get_mut(sel_idx) {
                s.color = [fg[0], fg[1], fg[2]];
            }
        }
        if button(ui, "+", None, ButtonVariant::Ghost, true).clicked() {
            opts.add_stop_at(0.5, fg, bg);
        }
        let can_del = cur_stops.len() > 2;
        if toolbar_icon_button(ui, Icon::Close, false, can_del, "Delete stop", 22.0).clicked()
            && can_del
        {
            opts.ensure_custom_stops(fg, bg);
            opts.remove_selected_stop();
        }
    });

    // 4. Shape dropdown (Linear / Bilinear / Radial / Square / Conical / Spiral)
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Shape")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("grad_shape_combo")
            .width(ctrl_w)
            .selected_text(opts.kind.label())
            .show_ui(ui, |ui| {
                for k in GradientKind::ALL {
                    ui.selectable_value(&mut opts.kind, k, k.label());
                }
            });
    });

    // 5. Repeat segmented control (3 mutually exclusive options per Rule #1)
    let rep_idx = match opts.repeat {
        GradientRepeat::None => 0,
        GradientRepeat::Forwards => 1,
        GradientRepeat::Alternating => 2,
    };
    let rep_out = segmented_control_sized(
        ui,
        &[
            SegmentOption {
                id: "grad-rep-none",
                label: "None",
                icon: None,
                tooltip: "Clamp ends",
            },
            SegmentOption {
                id: "grad-rep-fwd",
                label: "Repeat",
                icon: None,
                tooltip: "Repeat forwards",
            },
            SegmentOption {
                id: "grad-rep-alt",
                label: "Mirror",
                icon: None,
                tooltip: "Alternating / Mirror repeat",
            },
        ],
        rep_idx,
        row_w,
        DesignTokens::CONTROL_HEIGHT,
    );
    if let Some(idx) = rep_out.clicked_index {
        opts.repeat = match idx {
            1 => GradientRepeat::Forwards,
            2 => GradientRepeat::Alternating,
            _ => GradientRepeat::None,
        };
    }

    // 6. Blend mode + Opacity + Reverse + Dither
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Blend")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("grad_blend_mode")
            .width(ctrl_w)
            .selected_text(opts.blend_mode.label())
            .show_ui(ui, |ui| {
                for m in BlendMode::ALL {
                    ui.selectable_value(&mut opts.blend_mode, m, m.label());
                }
            });
    });

    let mut op_pct = opts.opacity * 100.0;
    if labeled_scrubber(
        ui,
        &mut op_pct,
        &ScrubberSpec {
            id_salt: "grad_opacity",
            label: "Opacity",
            min: 1.0,
            max: 100.0,
            default_value: 100.0,
            step: 1.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        opts.opacity = (op_pct / 100.0).clamp(0.01, 1.0);
    }

    setting_toggle_row(ui, "Reverse", &mut opts.reverse, "Reverse color ramp");
    setting_toggle_row(
        ui,
        "Dither",
        &mut opts.dither,
        "4×4 Bayer ordered dithering",
    );

    if draft.is_some() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let btn_w = ((row_w - gap) * 0.5).max(64.0);
            let apply_resp = ui
                .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                    ui.set_min_width(btn_w);
                    button(ui, "Apply", Some(Icon::Check), ButtonVariant::Primary, true)
                })
                .inner;
            push_semantic(
                semantics,
                "btn-grad-apply",
                "button",
                "Apply Gradient",
                apply_resp.rect,
                false,
            );
            if apply_resp.clicked() {
                intents.push(EditorUiIntent::CommitGradientRequested);
            }
            let cancel_resp = ui
                .allocate_ui(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT), |ui| {
                    ui.set_min_width(btn_w);
                    button(
                        ui,
                        "Cancel",
                        Some(Icon::Close),
                        ButtonVariant::Secondary,
                        true,
                    )
                })
                .inner;
            push_semantic(
                semantics,
                "btn-grad-cancel",
                "button",
                "Cancel Gradient",
                cancel_resp.rect,
                false,
            );
            if cancel_resp.clicked() {
                intents.push(EditorUiIntent::CancelGradientRequested);
            }
        });
    }
}

fn render_liquify_options(ui: &mut Ui, opts: &mut LiquifyToolOptions) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);

    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(
                egui::RichText::new("Mode")
                    .small()
                    .color(pal.text_secondary),
            ),
        );
        ComboBox::from_id_salt("liquify_mode_combo")
            .width(ctrl_w)
            .selected_text(opts.mode.label())
            .show_ui(ui, |ui| {
                for m in LiquifyMode::ALL {
                    ui.selectable_value(&mut opts.mode, m, m.label());
                }
            });
    });

    labeled_scrubber(
        ui,
        &mut opts.radius_px,
        &ScrubberSpec {
            id_salt: "liquify_radius",
            label: "Radius",
            min: 4.0,
            max: 400.0,
            default_value: 40.0,
            step: 2.0,
            decimals: 0,
            suffix: " px",
        },
    );

    let mut strength_pct = opts.strength * 100.0;
    if labeled_scrubber(
        ui,
        &mut strength_pct,
        &ScrubberSpec {
            id_salt: "liquify_strength",
            label: "Strength",
            min: 5.0,
            max: 100.0,
            default_value: 50.0,
            step: 1.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        opts.strength = (strength_pct / 100.0).clamp(0.05, 1.0);
    }
}

fn render_text_options(
    ui: &mut Ui,
    state: &EditorState,
    text_opts: &mut TextToolOptions,
    intents: &mut Vec<EditorUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    let active_text_layer = state.active_document().and_then(|d| {
        d.active_layer_id.and_then(|aid| {
            d.layers
                .iter()
                .find(|l| l.id == aid && l.kind == LayerKind::Text)
        })
    });

    ui.label(
        egui::RichText::new("Text Content")
            .size(DesignTokens::TEXT_CAPTION)
            .color(pal.text_secondary),
    );
    let edit_resp = ui.add(
        egui::TextEdit::multiline(&mut text_opts.text)
            .desired_rows(3)
            .desired_width(ui.available_width()),
    );

    let mut changed = edit_resp.changed();

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Size")
                .small()
                .color(pal.text_secondary),
        );
        if ui
            .add(
                egui::DragValue::new(&mut text_opts.font_size)
                    .range(6.0..=600.0)
                    .speed(1.0)
                    .suffix(" px"),
            )
            .changed()
        {
            changed = true;
        }
        if ui.toggle_value(&mut text_opts.bold, "B").changed() {
            changed = true;
        }
        if ui.toggle_value(&mut text_opts.italic, "I").changed() {
            changed = true;
        }
    });

    let align_idx = match text_opts.align {
        TextAlign::Left => 0,
        TextAlign::Center => 1,
        TextAlign::Right => 2,
    };
    let seg_w = ui.available_width().max(120.0);
    let align_seg = segmented_control_sized(
        ui,
        &[
            SegmentOption {
                id: "text-align-left",
                label: "Left",
                icon: None,
                tooltip: "Align Left",
            },
            SegmentOption {
                id: "text-align-center",
                label: "Center",
                icon: None,
                tooltip: "Align Center",
            },
            SegmentOption {
                id: "text-align-right",
                label: "Right",
                icon: None,
                tooltip: "Align Right",
            },
        ],
        align_idx,
        seg_w,
        DesignTokens::CONTROL_HEIGHT,
    );
    if let Some(new_idx) = align_seg.clicked_index {
        text_opts.align = match new_idx {
            1 => TextAlign::Center,
            2 => TextAlign::Right,
            _ => TextAlign::Left,
        };
        changed = true;
    }

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Leading")
                .small()
                .color(pal.text_secondary),
        );
        if ui
            .add(
                egui::DragValue::new(&mut text_opts.line_height)
                    .range(0.6..=3.0)
                    .speed(0.05),
            )
            .changed()
        {
            changed = true;
        }
        ui.label(
            egui::RichText::new("Track")
                .small()
                .color(pal.text_secondary),
        );
        if ui
            .add(
                egui::DragValue::new(&mut text_opts.letter_spacing)
                    .range(-20.0..=100.0)
                    .speed(0.5),
            )
            .changed()
        {
            changed = true;
        }
    });

    if let Some(layer) = active_text_layer {
        if changed && !layer.locked {
            let [bx, by, _, _] = layer.bounds_px.unwrap_or([32, 64, 32, 64]);
            intents.push(EditorUiIntent::UpdateTextLayer {
                layer_id: layer.id,
                spec: TextLayerSpec {
                    text: text_opts.text.clone(),
                    x: bx as f32 - layer.offset_x as f32,
                    y: by as f32 - layer.offset_y as f32,
                    font_size: text_opts.font_size,
                    color: state.fg_color,
                    align: text_opts.align,
                    bold: text_opts.bold,
                    italic: text_opts.italic,
                    line_height: text_opts.line_height,
                    letter_spacing: text_opts.letter_spacing,
                    max_width: None,
                },
                gesture_id: Some(format!("text-edit-{}", layer.id.0)),
            });
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!layer.locked, egui::Button::new("Rasterize Text"))
                .clicked()
            {
                intents.push(EditorUiIntent::Command(EditorCommand::RasterizeLayer {
                    layer_id: layer.id,
                }));
            }
        });
    } else if state.active_document().is_some() && ui.button("Add Text Layer").clicked() {
        intents.push(EditorUiIntent::AddTextLayer {
            name: None,
            spec: TextLayerSpec {
                text: text_opts.text.clone(),
                x: 48.0,
                y: 48.0,
                font_size: text_opts.font_size,
                color: state.fg_color,
                align: text_opts.align,
                bold: text_opts.bold,
                italic: text_opts.italic,
                line_height: text_opts.line_height,
                letter_spacing: text_opts.letter_spacing,
                max_width: None,
            },
        });
    }
}

fn vector_item_short_label(item: &VectorItem) -> &'static str {
    match item.geometry {
        VectorGeometry::Rect { .. } => "Rectangle",
        VectorGeometry::Ellipse { .. } => "Ellipse",
        VectorGeometry::Polygon { star: true, .. } => "Star",
        VectorGeometry::Polygon { star: false, .. } => "Polygon",
        VectorGeometry::Line { .. } => "Line",
        VectorGeometry::Path { .. } => "Path",
    }
}

/// Context-sensitive inspector for the active layer, hosted in the independent `Properties` tab.
fn render_properties_inspector(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
) {
    let Some(doc) = state.active_document() else {
        return;
    };
    let Some(aid) = primary_selected_object(canvas)
        .map(|object| object.layer_id())
        .or(doc.active_layer_id)
    else {
        return;
    };
    let Some(layer) = doc.layers.iter().find(|l| l.id == aid) else {
        return;
    };
    match layer.kind {
        LayerKind::Vector => {
            render_vector_properties_inspector(ui, state, doc_store, canvas, intents, aid)
        }
        LayerKind::Text => {
            render_text_properties_inspector(ui, state, doc_store, layer, intents);
        }
        LayerKind::Adjustment => render_adjustment_properties_inspector(ui, layer, intents),
        _ => render_layer_properties_info(ui, layer),
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    render_layer_custom_properties_section(ui, layer, intents);
}

/// Optional per-layer properties (`LayerProperties`: Fill Opacity, Color Tag, Blend-If).
/// Persisted as `None` when equal to defaults so layers without overrides stay lightweight.
fn render_layer_custom_properties_section(
    ui: &mut Ui,
    layer: &LayerSummary,
    intents: &mut Vec<EditorUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    let has_props = layer.properties.is_some();
    let mut props = layer.properties.clone().unwrap_or_default();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Layer Properties")
                .size(DesignTokens::TEXT_CAPTION)
                .strong()
                .color(pal.text_primary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if has_props
                && ui
                    .add_enabled(
                        !layer.locked,
                        egui::Button::new(
                            egui::RichText::new("Reset").size(DesignTokens::TEXT_CAPTION),
                        )
                        .frame(false),
                    )
                    .clicked()
            {
                intents.push(EditorUiIntent::Command(EditorCommand::SetLayerProperties {
                    layer_id: layer.id,
                    properties: None,
                    gesture_id: None,
                }));
            }
        });
    });

    ui.add_enabled_ui(!layer.locked, |ui| {
        let mut fill_pct = props.fill_opacity * 100.0;
        let out = labeled_scrubber(
            ui,
            &mut fill_pct,
            &ScrubberSpec {
                id_salt: "layer_props_fill_opacity",
                label: "Fill Opacity",
                min: 0.0,
                max: 100.0,
                default_value: 100.0,
                suffix: "%",
                decimals: 0,
                step: 1.0,
            },
        );
        if out.changed() {
            props.fill_opacity = (fill_pct / 100.0).clamp(0.0, 1.0);
            changed = true;
        }

        const COLOR_TAGS: [(&str, Option<[u8; 3]>); 8] = [
            ("None", None),
            ("Red", Some([224, 72, 72])),
            ("Orange", Some([234, 146, 56])),
            ("Yellow", Some([228, 198, 64])),
            ("Green", Some([74, 184, 108])),
            ("Blue", Some([78, 144, 232])),
            ("Purple", Some([162, 108, 228])),
            ("Gray", Some([140, 146, 156])),
        ];
        setting_row(ui, "Color Tag", |ui, _ctrl_w| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (name, rgb) in COLOR_TAGS {
                    let selected = props.color_tag == rgb;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                    let fill = match rgb {
                        Some([r, g, b]) => Color32::from_rgb(r, g, b),
                        None => pal.bg_canvas,
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
                    if rgb.is_none() {
                        ui.painter().line_segment(
                            [rect.left_bottom(), rect.right_top()],
                            Stroke::new(1.2, pal.text_muted),
                        );
                    }
                    let stroke = if selected {
                        Stroke::new(1.5, pal.accent)
                    } else {
                        Stroke::new(1.0, pal.border_strong)
                    };
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(4),
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                    if resp.on_hover_text(name).clicked() {
                        props.color_tag = rgb;
                        changed = true;
                    }
                }
            });
        });

        let mut blend_if = props.blend_if_enabled;
        if setting_toggle_row(ui, "Blend-If", &mut blend_if, "layer_props_blend_if").changed() {
            props.blend_if_enabled = blend_if;
            changed = true;
        }
        if props.blend_if_enabled {
            let mut this_lo = props.blend_if_this_range[0] as f32;
            let mut this_hi = props.blend_if_this_range[1] as f32;
            if labeled_scrubber(
                ui,
                &mut this_lo,
                &ScrubberSpec {
                    id_salt: "layer_props_this_min",
                    label: "This Min",
                    min: 0.0,
                    max: 255.0,
                    default_value: 0.0,
                    suffix: "",
                    decimals: 0,
                    step: 1.0,
                },
            )
            .changed()
            {
                props.blend_if_this_range[0] =
                    (this_lo.round() as u8).min(props.blend_if_this_range[1]);
                changed = true;
            }
            if labeled_scrubber(
                ui,
                &mut this_hi,
                &ScrubberSpec {
                    id_salt: "layer_props_this_max",
                    label: "This Max",
                    min: 0.0,
                    max: 255.0,
                    default_value: 255.0,
                    suffix: "",
                    decimals: 0,
                    step: 1.0,
                },
            )
            .changed()
            {
                props.blend_if_this_range[1] =
                    (this_hi.round() as u8).max(props.blend_if_this_range[0]);
                changed = true;
            }
            let mut under_lo = props.blend_if_underlying_range[0] as f32;
            let mut under_hi = props.blend_if_underlying_range[1] as f32;
            if labeled_scrubber(
                ui,
                &mut under_lo,
                &ScrubberSpec {
                    id_salt: "layer_props_under_min",
                    label: "Under Min",
                    min: 0.0,
                    max: 255.0,
                    default_value: 0.0,
                    suffix: "",
                    decimals: 0,
                    step: 1.0,
                },
            )
            .changed()
            {
                props.blend_if_underlying_range[0] =
                    (under_lo.round() as u8).min(props.blend_if_underlying_range[1]);
                changed = true;
            }
            if labeled_scrubber(
                ui,
                &mut under_hi,
                &ScrubberSpec {
                    id_salt: "layer_props_under_max",
                    label: "Under Max",
                    min: 0.0,
                    max: 255.0,
                    default_value: 255.0,
                    suffix: "",
                    decimals: 0,
                    step: 1.0,
                },
            )
            .changed()
            {
                props.blend_if_underlying_range[1] =
                    (under_hi.round() as u8).max(props.blend_if_underlying_range[0]);
                changed = true;
            }
        }
    });

    if changed && !layer.locked {
        let next: Option<LayerProperties> = if props.is_default() {
            None
        } else {
            Some(props)
        };
        intents.push(EditorUiIntent::Command(EditorCommand::SetLayerProperties {
            layer_id: layer.id,
            properties: next,
            gesture_id: Some(format!("layer-props-{}", layer.id.0)),
        }));
    }
}

/// Dockable Color panel: FG/BG swatches, Swap/Reset, RGB scrubbers, and quick palette.
fn render_color_panel(ui: &mut Ui, state: &EditorState, intents: &mut Vec<EditorUiIntent>) {
    let pal = active_palette(ui.ctx());
    let mut fg = state.fg_color;
    let bg = state.bg_color;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (fg_rect, fg_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
        ui.painter().rect_filled(
            fg_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(fg[0], fg[1], fg[2], fg[3]),
        );
        ui.painter().rect_stroke(
            fg_rect,
            CornerRadius::same(4),
            Stroke::new(1.5, pal.accent),
            egui::StrokeKind::Inside,
        );
        if fg_resp.on_hover_text("Foreground Color").clicked() {
            intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::Foreground,
            ));
        }

        let (bg_rect, bg_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
        ui.painter().rect_filled(
            bg_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], bg[3]),
        );
        ui.painter().rect_stroke(
            bg_rect,
            CornerRadius::same(4),
            Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        if bg_resp.on_hover_text("Background Color").clicked() {
            intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::Background,
            ));
        }

        if toolbar_icon_button(ui, Icon::SwapColors, false, true, "Swap FG / BG (X)", 26.0)
            .clicked()
        {
            intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
        }
        if toolbar_icon_button(ui, Icon::Refresh, false, true, "Reset Colors (D)", 26.0).clicked() {
            intents.push(EditorUiIntent::Command(EditorCommand::ResetColors));
        }
    });

    ui.add_space(6.0);
    let mut r = fg[0] as f32;
    let mut g = fg[1] as f32;
    let mut b = fg[2] as f32;
    let mut rgb_changed = false;
    rgb_changed |= labeled_scrubber(
        ui,
        &mut r,
        &ScrubberSpec {
            id_salt: "color_panel_r",
            label: "R",
            min: 0.0,
            max: 255.0,
            default_value: 0.0,
            suffix: "",
            decimals: 0,
            step: 1.0,
        },
    )
    .changed();
    rgb_changed |= labeled_scrubber(
        ui,
        &mut g,
        &ScrubberSpec {
            id_salt: "color_panel_g",
            label: "G",
            min: 0.0,
            max: 255.0,
            default_value: 0.0,
            suffix: "",
            decimals: 0,
            step: 1.0,
        },
    )
    .changed();
    rgb_changed |= labeled_scrubber(
        ui,
        &mut b,
        &ScrubberSpec {
            id_salt: "color_panel_b",
            label: "B",
            min: 0.0,
            max: 255.0,
            default_value: 0.0,
            suffix: "",
            decimals: 0,
            step: 1.0,
        },
    )
    .changed();
    if rgb_changed {
        fg = [r.round() as u8, g.round() as u8, b.round() as u8, 255];
        intents.push(EditorUiIntent::Command(EditorCommand::SetForegroundColor {
            rgba: fg,
        }));
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("Swatches")
            .size(DesignTokens::TEXT_CAPTION)
            .strong()
            .color(pal.text_secondary),
    );
    ui.add_space(4.0);
    const SWATCHES: [[u8; 3]; 16] = [
        [0, 0, 0],
        [64, 64, 64],
        [148, 148, 148],
        [255, 255, 255],
        [224, 60, 60],
        [238, 134, 48],
        [242, 206, 58],
        [72, 184, 96],
        [46, 178, 194],
        [64, 128, 236],
        [146, 92, 224],
        [226, 86, 168],
        [136, 84, 52],
        [242, 198, 168],
        [36, 78, 136],
        [36, 112, 72],
    ];
    for row in SWATCHES.chunks(8) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for &[sr, sg, sb] in row {
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(3),
                    Color32::from_rgb(sr, sg, sb),
                );
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(3),
                    Stroke::new(1.0, pal.border_strong),
                    egui::StrokeKind::Inside,
                );
                if resp.clicked() {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetForegroundColor {
                        rgba: [sr, sg, sb, 255],
                    }));
                }
            }
        });
        ui.add_space(3.0);
    }
}

/// Dockable Adjustments panel: 1-click creation of any of the 12 non-destructive Adjustment Layers
/// directly sourced from `filter_dialogs::ALL_FILTER_CATALOG` + quick `All Filters…` launcher.
fn render_adjustments_panel(ui: &mut Ui, state: &EditorState, intents: &mut Vec<EditorUiIntent>) {
    use super::filter_dialogs::{ALL_FILTER_CATALOG, CatalogFilterKind};

    let pal = active_palette(ui.ctx());
    let has_doc = state.active_document().is_some();

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("New Adjustment Layer")
                .size(DesignTokens::TEXT_CAPTION)
                .strong()
                .color(pal.text_primary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if button(
                ui,
                "All Filters…",
                Some(Icon::Sliders),
                ButtonVariant::Secondary,
                has_doc,
            )
            .clicked()
            {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(
                    AdjustmentSpec::default_brightness_contrast(),
                ));
            }
        });
    });
    ui.add_space(6.0);

    let entries: Vec<_> = ALL_FILTER_CATALOG
        .iter()
        .filter(|e| e.is_adjustment)
        .collect();
    let btn_w = ((ui.available_width() - 6.0) * 0.5).max(80.0);
    for pair in entries.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for entry in pair {
                if ui
                    .add_enabled(
                        has_doc,
                        egui::Button::new(
                            egui::RichText::new(entry.label).size(DesignTokens::TEXT_CAPTION),
                        )
                        .min_size(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT)),
                    )
                    .clicked()
                    && let CatalogFilterKind::Adjustment(spec) = (entry.default_kind)()
                {
                    intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(spec));
                }
            }
        });
        ui.add_space(4.0);
    }
}

/// Render any dynamically registered plugin dock panel (e.g., `dewatermark_editor_panel`,
/// `rembg_editor_panel`, or third-party `"editor"` plugins) using L2 `render_plugin_panel_body`.
fn render_plugin_dock_panel(
    ui: &mut Ui,
    unique_id: &str,
    state: &EditorState,
    plugin_bridge: &mut fw_shell::plugin::AppPluginBridge,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let has_doc = state.active_document().is_some();
    let busy = plugin_bridge.is_busy();
    let panel = plugin_bridge
        .ensure_discovered(false)
        .find_panel(unique_id)
        .cloned();
    let Some(panel) = panel else {
        ui.label(
            egui::RichText::new("Plugin panel unavailable")
                .color(active_palette(ui.ctx()).text_muted),
        );
        sidebar_spring(ui);
        return;
    };

    let param_rows = plugin_bridge.plugin_param_rows(&panel.plugin_id, &panel.spec.param_keys);
    let mut fields: Vec<PluginParamField> = param_rows
        .into_iter()
        .map(|p| {
            let kind = match p.kind {
                "bool" => PluginParamKind::Bool,
                "int" => PluginParamKind::Int,
                "float" => PluginParamKind::Float,
                "enum" => PluginParamKind::Enum,
                "color" => PluginParamKind::Color,
                "path" => PluginParamKind::Path,
                "language" => PluginParamKind::Language,
                _ => PluginParamKind::Text,
            };
            PluginParamField::new(p.key, p.label, kind, p.value)
                .with_options(p.options)
                .with_option_labels(p.option_labels)
                .with_default(p.default_value)
                .with_enabled_rule(p.enabled_when.map(|c| PluginParamRule {
                    key: c.key,
                    equals: c.equals,
                    not_equals: c.not_equals,
                    one_of: c.one_of,
                }))
                .with_visible_rule(p.visible_when.map(|c| PluginParamRule {
                    key: c.key,
                    equals: c.equals,
                    not_equals: c.not_equals,
                    one_of: c.one_of,
                }))
                .with_show_in_settings(p.show_in_settings)
        })
        .collect();

    let actions: Vec<PluginPanelActionView> = panel
        .spec
        .actions
        .iter()
        .map(|a| PluginPanelActionView {
            id: a.id.clone(),
            label: a.label.clone(),
            icon: Some(Icon::Sparkles),
            primary: a.primary,
            enabled: has_doc && !busy,
        })
        .collect();

    let active_job = busy.then(|| PluginJobProgress {
        stage: "Running plugin…".to_owned(),
        percent: None,
        message: String::new(),
    });

    let vm = PluginPanelViewModel {
        plugin_id: panel.plugin_id.clone(),
        panel_id: panel.spec.id.clone(),
        description: String::new(),
        has_options: false,
        options_open: false,
        actions,
        active_job,
        notice: None,
        kv_sections: Vec::new(),
        text_blocks: Vec::new(),
        open_paths: Vec::new(),
        region_tool: None,
    };

    let mut sem_items: Vec<PluginPanelSemanticItem> = Vec::new();
    let outcome: PluginPanelOutcome =
        render_plugin_panel_body(ui, &vm, &mut fields, &mut sem_items);
    for item in sem_items {
        semantics.push(ViewportSemanticNode {
            id: item.id,
            role: item.role.to_owned(),
            label: item.label,
            rect: Some(item.rect),
            enabled: item.enabled,
            selected: item.selected,
            visible: true,
            value: item.value,
        });
    }

    if outcome.open_settings_clicked {
        intents.push(EditorUiIntent::OpenPluginSettings);
    }
    if outcome.cancel_job_clicked {
        plugin_bridge.cancel_all();
    }
    if let Some((key, value)) = outcome.changed_param {
        plugin_bridge.save_param_value(&panel.plugin_id, key, value);
    }
    if let Some(action_id) = outcome.clicked_action_id {
        intents.push(EditorUiIntent::RunPluginPanelAction {
            plugin_id: panel.plugin_id,
            action_id,
        });
    }
}

/// Read-only geometry metadata for Raster/Group layers (and a footer on Text/Adjustment).
fn render_layer_properties_info(ui: &mut Ui, layer: &LayerSummary) {
    setting_row(ui, "Layer", |ui, ctrl_w| {
        truncated_label(ui, &layer.name, ctrl_w);
    });
    let [x0, y0, x1, y1] = layer.bounds_px.unwrap_or([0, 0, 0, 0]);
    setting_row(ui, "Position", |ui, ctrl_w| {
        ui.add_sized(
            [ctrl_w, DesignTokens::CONTROL_HEIGHT],
            egui::Label::new(
                egui::RichText::new(format!("{x0}, {y0}"))
                    .monospace()
                    .color(active_palette(ui.ctx()).text_primary),
            )
            .truncate(),
        );
    });
    setting_row(ui, "Bounds", |ui, ctrl_w| {
        ui.add_sized(
            [ctrl_w, DesignTokens::CONTROL_HEIGHT],
            egui::Label::new(
                egui::RichText::new(format!("{} × {}", (x1 - x0).max(0), (y1 - y0).max(0)))
                    .monospace()
                    .color(active_palette(ui.ctx()).text_primary),
            )
            .truncate(),
        );
    });
    setting_row(ui, "Opacity", |ui, ctrl_w| {
        ui.add_sized(
            [ctrl_w, DesignTokens::CONTROL_HEIGHT],
            egui::Label::new(
                egui::RichText::new(format!("{}%", (layer.opacity * 100.0).round() as i32))
                    .monospace()
                    .color(active_palette(ui.ctx()).text_primary),
            )
            .truncate(),
        );
    });
}

/// Live parametric Text layer properties; edits go through `UpdateTextLayer` with a gesture id.
fn render_text_properties_inspector(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    layer: &LayerSummary,
    intents: &mut Vec<EditorUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    let Some(doc) = state.active_document() else {
        return;
    };
    let Some(mut spec) = doc_store.read().ok().and_then(|guard| {
        guard
            .get(doc.id)
            .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer.id))
            .and_then(|l| l.text_data())
            .map(|t| t.spec.clone())
    }) else {
        render_layer_properties_info(ui, layer);
        return;
    };

    ui.label(
        egui::RichText::new("Text Properties")
            .size(DesignTokens::TEXT_CAPTION)
            .strong()
            .color(pal.text_primary),
    );
    let mut changed = ui
        .add(
            egui::TextEdit::multiline(&mut spec.text)
                .desired_rows(3)
                .desired_width(ui.available_width()),
        )
        .changed();
    setting_row(ui, "Font Size", |ui, ctrl_w| {
        changed |= ui
            .add_sized(
                [ctrl_w, DesignTokens::CONTROL_HEIGHT],
                egui::DragValue::new(&mut spec.font_size)
                    .range(6.0..=600.0)
                    .speed(1.0)
                    .suffix(" px"),
            )
            .changed();
    });
    setting_row(ui, "Color", |ui, _ctrl_w| {
        let mut color = Color32::from_rgba_unmultiplied(
            spec.color[0],
            spec.color[1],
            spec.color[2],
            spec.color[3],
        );
        if egui::color_picker::color_edit_button_srgba(
            ui,
            &mut color,
            egui::color_picker::Alpha::OnlyBlend,
        )
        .changed()
        {
            spec.color = color.to_srgba_unmultiplied();
            changed = true;
        }
    });
    setting_row(ui, "Align", |ui, ctrl_w| {
        let idx = match spec.align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        let out = segmented_control_sized(
            ui,
            &[
                SegmentOption {
                    id: "text-prop-left",
                    label: "Left",
                    icon: None,
                    tooltip: "Align Left",
                },
                SegmentOption {
                    id: "text-prop-center",
                    label: "Center",
                    icon: None,
                    tooltip: "Align Center",
                },
                SegmentOption {
                    id: "text-prop-right",
                    label: "Right",
                    icon: None,
                    tooltip: "Align Right",
                },
            ],
            idx,
            ctrl_w,
            DesignTokens::CONTROL_HEIGHT,
        );
        if let Some(new_idx) = out.clicked_index {
            spec.align = match new_idx {
                1 => TextAlign::Center,
                2 => TextAlign::Right,
                _ => TextAlign::Left,
            };
            changed = true;
        }
    });
    setting_row(ui, "Style", |ui, _ctrl_w| {
        changed |= ui.toggle_value(&mut spec.bold, "B").changed();
        changed |= ui.toggle_value(&mut spec.italic, "I").changed();
    });
    render_layer_properties_info(ui, layer);

    if changed && !layer.locked {
        let [bx, by, _, _] = layer.bounds_px.unwrap_or([32, 64, 32, 64]);
        spec.x = bx as f32 - layer.offset_x as f32;
        spec.y = by as f32 - layer.offset_y as f32;
        intents.push(EditorUiIntent::UpdateTextLayer {
            layer_id: layer.id,
            spec,
            gesture_id: Some(format!("text-props-{}", layer.id.0)),
        });
    }
}

/// Non-destructive Adjustment layer properties: live effect switcher (from `ALL_FILTER_CATALOG`)
/// + full modal editor (with All Filters dropdown) + geometry.
fn render_adjustment_properties_inspector(
    ui: &mut Ui,
    layer: &LayerSummary,
    intents: &mut Vec<EditorUiIntent>,
) {
    use super::filter_dialogs::{ALL_FILTER_CATALOG, CatalogFilterKind};

    ui.label(
        egui::RichText::new("Adjustment Properties")
            .size(DesignTokens::TEXT_CAPTION)
            .strong()
            .color(active_palette(ui.ctx()).text_primary),
    );
    let current_label = layer.adjustment_label.as_deref().unwrap_or("Adjustment");
    setting_row(ui, "Effect", |ui, ctrl_w| {
        ui.add_enabled_ui(!layer.locked, |ui| {
            ComboBox::from_id_salt(("adj_prop_effect", layer.id.0))
                .width(ctrl_w)
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for entry in ALL_FILTER_CATALOG.iter().filter(|e| e.is_adjustment) {
                        let is_selected = entry.label.eq_ignore_ascii_case(current_label);
                        if ui.selectable_label(is_selected, entry.label).clicked()
                            && !is_selected
                            && let CatalogFilterKind::Adjustment(spec) = (entry.default_kind)()
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::UpdateAdjustmentLayer {
                                    layer_id: layer.id,
                                    spec,
                                    gesture_id: None,
                                },
                            ));
                        }
                    }
                });
        });
    });
    if button(
        ui,
        "Edit in Dialog…",
        Some(Icon::Sliders),
        ButtonVariant::Secondary,
        !layer.locked,
    )
    .clicked()
    {
        intents.push(EditorUiIntent::OpenEditAdjustmentLayerDialog(layer.id));
    }
    ui.add_space(4.0);
    render_layer_properties_info(ui, layer);
}

/// Live Vector Shape Properties Inspector (Photoshop-style realtime Fill, Stroke, Width,
/// Corner Radius, Sides, Star ratio, Arrows via coalesced `UpdateVectorItem`).
fn render_vector_properties_inspector(
    ui: &mut Ui,
    state: &EditorState,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
    intents: &mut Vec<EditorUiIntent>,
    aid: LayerId,
) {
    let Some(doc) = state.active_document() else {
        return;
    };
    let Some(layer_sum) = doc.layers.iter().find(|l| l.id == aid) else {
        return;
    };
    if layer_sum.kind != LayerKind::Vector {
        return;
    }

    let items: Vec<VectorItem> = doc_store
        .read()
        .ok()
        .and_then(|guard| {
            guard
                .get(doc.id)
                .and_then(|d| d.layers.iter().find(|l| l.meta.id == aid))
                .and_then(|l| l.vector_data())
                .map(|v| v.items.clone())
        })
        .unwrap_or_default();
    if items.is_empty() {
        return;
    }

    let pal = active_palette(ui.ctx());
    let selected = selected_vector_items(&items, canvas, aid);
    if selected.len() >= 2 {
        ui.label(
            egui::RichText::new(format!("{} objects", selected.len()))
                .size(DesignTokens::TEXT_CAPTION)
                .strong()
                .color(pal.text_primary),
        );
        let mut bounds: Option<[f32; 4]> = None;
        for item in &selected {
            if let Some(b) = editor_core::vector_item_bounds(item) {
                bounds = Some(match bounds {
                    Some([x0, y0, x1, y1]) => {
                        [x0.min(b[0]), y0.min(b[1]), x1.max(b[2]), y1.max(b[3])]
                    }
                    None => b,
                });
            }
        }
        if let Some([x0, y0, x1, y1]) = bounds {
            let off_x = layer_sum.offset_x as f32;
            let off_y = layer_sum.offset_y as f32;
            setting_row(ui, "Position", |ui, ctrl_w| {
                ui.add_sized(
                    [ctrl_w, DesignTokens::CONTROL_HEIGHT],
                    egui::Label::new(
                        egui::RichText::new(format!("{}, {}", x0 + off_x, y0 + off_y)).monospace(),
                    )
                    .truncate(),
                );
            });
            setting_row(ui, "Bounds", |ui, ctrl_w| {
                ui.add_sized(
                    [ctrl_w, DesignTokens::CONTROL_HEIGHT],
                    egui::Label::new(
                        egui::RichText::new(format!("{} × {}", x1 - x0, y1 - y0)).monospace(),
                    )
                    .truncate(),
                );
            });
        }
        return;
    }
    if selected.is_empty() {
        ui.label(
            egui::RichText::new("No object selected")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    }

    let sel_id_key = egui::Id::unique("editor_vector_inspector_item_id");
    let selected_id = selected[0].id;
    let mut selected_idx = items
        .iter()
        .position(|it| it.id == selected_id)
        .unwrap_or(0);

    let is_path_item = matches!(items[selected_idx].geometry, VectorGeometry::Path { .. });
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(if is_path_item {
                "Path Properties"
            } else {
                "Shape Properties"
            })
            .size(DesignTokens::TEXT_CAPTION)
            .strong()
            .color(pal.text_primary),
        );
        if items.len() > 1 {
            ComboBox::from_id_salt("vec_prop_item_combo")
                .width(ui.available_width().max(90.0))
                .selected_text(format!(
                    "#{} {}",
                    selected_idx + 1,
                    vector_item_short_label(&items[selected_idx])
                ))
                .show_ui(ui, |ui| {
                    for (idx, it) in items.iter().enumerate() {
                        let lbl = format!("#{} {}", idx + 1, vector_item_short_label(it));
                        if ui.selectable_label(idx == selected_idx, lbl).clicked() {
                            selected_idx = idx;
                        }
                    }
                });
        }
    });
    ui.ctx()
        .data_mut(|d| d.insert_temp(sel_id_key, items[selected_idx].id));

    let locked = layer_sum.locked;
    let mut item = items[selected_idx].clone();
    let mut changed = false;

    ui.add_enabled_ui(!locked, |ui| {
        // Fill row
        ui.horizontal(|ui| {
            let mut has_fill = item.fill_rgba.is_some();
            if ui.checkbox(&mut has_fill, "Fill").changed() {
                item.fill_rgba = if has_fill { Some(state.fg_color) } else { None };
                changed = true;
            }
            if let Some(rgba) = item.fill_rgba.as_mut() {
                let mut c = Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]);
                if egui::color_picker::color_edit_button_srgba(
                    ui,
                    &mut c,
                    egui::color_picker::Alpha::OnlyBlend,
                )
                .changed()
                {
                    *rgba = c.to_srgba_unmultiplied();
                    changed = true;
                }
            }
        });

        // Stroke row
        ui.horizontal(|ui| {
            let mut has_stroke = item.stroke.is_some();
            if ui.checkbox(&mut has_stroke, "Stroke").changed() {
                item.stroke = if has_stroke {
                    Some(VectorStrokeStyle {
                        rgba: state.bg_color,
                        width_px: 3.0,
                        ..Default::default()
                    })
                } else {
                    None
                };
                changed = true;
            }
            if let Some(st) = item.stroke.as_mut() {
                let mut c =
                    Color32::from_rgba_unmultiplied(st.rgba[0], st.rgba[1], st.rgba[2], st.rgba[3]);
                if egui::color_picker::color_edit_button_srgba(
                    ui,
                    &mut c,
                    egui::color_picker::Alpha::OnlyBlend,
                )
                .changed()
                {
                    st.rgba = c.to_srgba_unmultiplied();
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut st.width_px)
                            .range(0.5..=256.0)
                            .speed(0.2)
                            .suffix(" px"),
                    )
                    .changed()
                {
                    changed = true;
                }
            }
        });

        if let Some(st) = item.stroke.as_mut() {
            let align_idx = match st.align {
                VectorStrokeAlign::Center => 0,
                VectorStrokeAlign::Inside => 1,
                VectorStrokeAlign::Outside => 2,
            };
            let align_opts = [
                SegmentOption {
                    id: "vec-stroke-center",
                    label: "Center",
                    icon: None,
                    tooltip: "Center stroke on path",
                },
                SegmentOption {
                    id: "vec-stroke-inside",
                    label: "Inside",
                    icon: None,
                    tooltip: "Align stroke inside shape",
                },
                SegmentOption {
                    id: "vec-stroke-outside",
                    label: "Outside",
                    icon: None,
                    tooltip: "Align stroke outside shape",
                },
            ];
            let seg = segmented_control_sized(
                ui,
                &align_opts,
                align_idx,
                ui.available_width().max(120.0),
                DesignTokens::CONTROL_HEIGHT,
            );
            if let Some(idx) = seg.clicked_index {
                st.align = match idx {
                    1 => VectorStrokeAlign::Inside,
                    2 => VectorStrokeAlign::Outside,
                    _ => VectorStrokeAlign::Center,
                };
                changed = true;
            }
        }

        // Geometry-specific live controls
        match &mut item.geometry {
            VectorGeometry::Rect {
                width,
                height,
                corner_radius,
                ..
            } => {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Radius")
                            .small()
                            .color(pal.text_secondary),
                    );
                    if ui
                        .add(
                            egui::DragValue::new(corner_radius)
                                .range(0.0..=200.0)
                                .speed(0.5)
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("W").small().color(pal.text_secondary));
                    if ui
                        .add(egui::DragValue::new(width).range(1.0..=16384.0).speed(1.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(egui::RichText::new("H").small().color(pal.text_secondary));
                    if ui
                        .add(egui::DragValue::new(height).range(1.0..=16384.0).speed(1.0))
                        .changed()
                    {
                        changed = true;
                    }
                });
            }
            VectorGeometry::Ellipse { rx, ry, .. } => {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("RX").small().color(pal.text_secondary));
                    if ui
                        .add(egui::DragValue::new(rx).range(1.0..=8192.0).speed(1.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(egui::RichText::new("RY").small().color(pal.text_secondary));
                    if ui
                        .add(egui::DragValue::new(ry).range(1.0..=8192.0).speed(1.0))
                        .changed()
                    {
                        changed = true;
                    }
                });
            }
            VectorGeometry::Polygon {
                sides,
                star,
                inner_radius_ratio,
                rotation_deg,
                ..
            } => {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Sides")
                            .small()
                            .color(pal.text_secondary),
                    );
                    if ui.add(egui::DragValue::new(sides).range(3..=24)).changed() {
                        changed = true;
                    }
                    if ui.checkbox(star, "Star").changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    if *star {
                        ui.label(
                            egui::RichText::new("Inner")
                                .small()
                                .color(pal.text_secondary),
                        );
                        if ui
                            .add(
                                egui::DragValue::new(inner_radius_ratio)
                                    .range(0.10..=0.95)
                                    .speed(0.01),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    }
                    ui.label(egui::RichText::new("Rot").small().color(pal.text_secondary));
                    if ui
                        .add(
                            egui::DragValue::new(rotation_deg)
                                .range(-180.0..=180.0)
                                .speed(1.0)
                                .suffix("°"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
            }
            VectorGeometry::Line {
                arrow_start,
                arrow_end,
                ..
            } => {
                ui.horizontal(|ui| {
                    if ui.checkbox(arrow_start, "Start Arrow").changed() {
                        changed = true;
                    }
                    if ui.checkbox(arrow_end, "End Arrow").changed() {
                        changed = true;
                    }
                });
            }
            VectorGeometry::Path { commands, closed } => {
                let anchor_count = commands
                    .iter()
                    .filter(|c| !matches!(c, editor_protocol::VectorPathCommand::Close))
                    .count();
                let seg_count = if *closed {
                    anchor_count
                } else {
                    anchor_count.saturating_sub(1)
                };
                setting_row(ui, "Nodes", |ui, ctrl_w| {
                    ui.add_sized(
                        [ctrl_w, DesignTokens::CONTROL_HEIGHT],
                        egui::Label::new(
                            egui::RichText::new(format!("{anchor_count} nodes · {seg_count} segs"))
                                .monospace()
                                .color(pal.text_secondary),
                        )
                        .truncate(),
                    );
                });
                let mut is_closed = *closed;
                if setting_toggle_row(ui, "Closed", &mut is_closed, "path_prop_closed").changed() {
                    *closed = is_closed;
                    if is_closed {
                        if !matches!(
                            commands.last(),
                            Some(editor_protocol::VectorPathCommand::Close)
                        ) {
                            commands.push(editor_protocol::VectorPathCommand::Close);
                        }
                    } else {
                        commands
                            .retain(|c| !matches!(c, editor_protocol::VectorPathCommand::Close));
                    }
                    changed = true;
                }
                let fr_idx = match item.fill_rule {
                    editor_protocol::VectorFillRule::NonZero => 0,
                    editor_protocol::VectorFillRule::EvenOdd => 1,
                };
                setting_row(ui, "Fill Rule", |ui, ctrl_w| {
                    let fr_opts = [
                        SegmentOption {
                            id: "path-fr-nonzero",
                            label: "NonZero",
                            icon: None,
                            tooltip: "Non-zero winding rule",
                        },
                        SegmentOption {
                            id: "path-fr-evenodd",
                            label: "EvenOdd",
                            icon: None,
                            tooltip: "Even-odd fill rule",
                        },
                    ];
                    let out = segmented_control_sized(
                        ui,
                        &fr_opts,
                        fr_idx,
                        ctrl_w,
                        DesignTokens::CONTROL_HEIGHT,
                    );
                    if let Some(idx) = out.clicked_index {
                        item.fill_rule = if idx == 1 {
                            editor_protocol::VectorFillRule::EvenOdd
                        } else {
                            editor_protocol::VectorFillRule::NonZero
                        };
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Reverse").clicked() {
                        intents.push(EditorUiIntent::Command(EditorCommand::ReverseVectorPath {
                            layer_id: aid,
                            item_id: item.id,
                        }));
                    }
                    if ui.button("Simplify").clicked() {
                        intents.push(EditorUiIntent::Command(EditorCommand::SimplifyVectorPath {
                            layer_id: aid,
                            item_id: item.id,
                            tolerance_px: 1.5,
                        }));
                    }
                    if ui.button("Stroke → Path").clicked() {
                        intents.push(EditorUiIntent::Command(
                            EditorCommand::StrokeVectorItemToPath {
                                layer_id: aid,
                                item_id: item.id,
                            },
                        ));
                    }
                });
            }
        }

        ui.horizontal(|ui| {
            if !matches!(item.geometry, VectorGeometry::Path { .. })
                && ui.button("Convert to Path").clicked()
            {
                let (commands, closed) =
                    editor_core::vector::geometry_to_bezier_path(&item.geometry);
                let mut converted = item.clone();
                converted.geometry = VectorGeometry::Path { commands, closed };
                intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
                    layer_id: aid,
                    item: converted,
                    gesture_id: None,
                }));
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::PathSelect,
                }));
            }
            if ui.button("Delete Shape").clicked() {
                intents.push(EditorUiIntent::Command(EditorCommand::DeleteVectorItem {
                    layer_id: aid,
                    item_id: item.id,
                }));
            }
            if ui.button("Rasterize").clicked() {
                intents.push(EditorUiIntent::Command(EditorCommand::RasterizeLayer {
                    layer_id: aid,
                }));
            }
        });
    });

    if changed {
        intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
            layer_id: aid,
            item,
            gesture_id: Some(format!("vec-prop-{}-{}", aid.0, items[selected_idx].id.0)),
        }));
    }

    ui.separator();
}

#[cfg(test)]
mod dock_tests {
    use super::*;

    #[test]
    fn float_tab_detaches_only_the_requested_tab() {
        let mut dock = TabbedSidebarDockState::new(&[
            &["tool_options", "properties", "history"][..],
            &["layers"][..],
        ]);
        float_tab_in_dock(&mut dock, "properties");
        assert!(dock.is_open("properties"));
        let gi = dock.group_of("properties").unwrap();
        assert_eq!(dock.groups[gi].tabs, vec!["properties"]);
        assert!(dock.is_floating(&dock.groups[gi].id));
        assert_eq!(dock.groups[0].tabs, vec!["tool_options", "history"]);
    }

    #[test]
    fn float_tab_toggles_single_tab_group() {
        let mut dock = TabbedSidebarDockState::new(&[&["layers"]]);
        float_tab_in_dock(&mut dock, "layers");
        let gid = dock.groups[0].id.clone();
        assert!(dock.is_floating(&gid));
        float_tab_in_dock(&mut dock, "layers");
        assert!(!dock.is_floating(&gid));
    }
}
