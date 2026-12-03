//! Dockable, collapsible, resizable, and floating right panels (`Layers` & `History`)
//! built directly on shared `comp_egui_kit::sidebar` primitives.

use std::collections::HashMap;

use comp_egui_kit::sidebar::MIN_SIDEBAR_PANEL_HEIGHT;
use comp_egui_kit::size_binding::{SizeBindingNode, width_height_ratio};
use comp_egui_kit::{
    ButtonVariant, DesignTokens, FloatingPanelPlacement, Icon, PanelChrome, RATIO_PRESETS,
    ScrubberSpec, SidebarDockStyle, SidebarPanelOutcome, SidebarPanelSpec, SidebarPanelTab,
    SidebarSide, active_palette, button, fit_ratio_to_grid, floating_panel, floating_panel_tabbed,
    format_ratio, labeled_scrubber, lora_presets_for, paint_alpha_checkerboard, paint_icon,
    sidebar_container_side_styled, sidebar_panel, sidebar_panel_tabbed, sidebar_seamless_splitter,
    sidebar_spring, sidebar_spring_reserving, toggle_switch, toolbar_icon_button, truncated_label,
};
use comp_egui_viewport::SemanticCollector;
use editor_core::{SharedDocumentStore, fetch_layer_mask_thumbnail, fetch_layer_thumbnail};
use editor_protocol::{
    BlendMode, DocumentId, DocumentSummary, EditorCommand, EditorState, EditorTool,
    LayerEditTarget, LayerId, LayerMaskMode, SelectionMode,
};
use egui::{
    ColorImage, ComboBox, CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2,
};

use super::{
    CropAnchor, CropToolState, EditorUiIntent, LayerContextTarget, MaskViewMode, PaintToolOptions,
    PasteOptionsState, SelectionToolOptions, TOOLBAR_BTN_SIZE, push_semantic,
};
use crate::ui_prefs::EditorUiPrefs;

const RIGHT_IDS: [&str; 2] = ["layers", "history"];

pub type LayerThumbTextureMap = HashMap<(DocumentId, LayerId), (u64, TextureHandle)>;

pub struct LayersPanelUiState<'a> {
    pub doc_store: &'a SharedDocumentStore,
    pub thumbs: &'a mut LayerThumbTextureMap,
    pub mask_thumbs: &'a mut LayerThumbTextureMap,
    pub drag_reorder_layer: &'a mut Option<LayerId>,
    pub drag_mask_layer: &'a mut Option<LayerId>,
    pub opacity_gesture_id: &'a mut Option<String>,
    pub next_gesture_seq: &'a mut u64,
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
    crop_tool: &mut CropToolState,
    default_width: f32,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    zoom: f32,
    semantics: &mut SemanticCollector,
) -> (Option<f32>, Vec<EditorUiIntent>) {
    let mut intents = Vec::new();
    let active: Vec<&str> = RIGHT_IDS
        .iter()
        .copied()
        .filter(|&id| match id {
            "layers" => prefs.show_layers_panel,
            "history" => prefs.show_history_panel,
            _ => false,
        })
        .collect();
    if active.is_empty() {
        return (None, intents);
    }

    let docked = prefs.right_dock.docked_visible_ids(&active);
    let floating = prefs.right_dock.floating_visible_ids(&active);

    // The utility panel hosts the context-sensitive Tool Options and the undo History as tabs;
    // its first tab label follows the active tool ("Move Options", "Zoom Options", ...).
    let tool_tab_label = format!("{} Options", state.active_tool.short_name());
    let utility_tabs = [
        SidebarPanelTab {
            id: "tool_options",
            label: tool_tab_label.as_str(),
        },
        SidebarPanelTab {
            id: "history",
            label: "History",
        },
    ];

    let docked_w = if !docked.is_empty() {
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
                // Seamless dock container does not wrap in an outer ScrollArea, so `available_height()`
                // is the exact viewport budget for the dock.
                let dock_h = ui.available_height().max(180.0);
                let mut dock = std::mem::take(&mut prefs.right_dock);
                let ordered = dock.docked_visible_ids(&active);
                let total = ordered.len();
                let collapsed_count = ordered.iter().filter(|&&id| dock.is_collapsed(id)).count();
                let expanded_count = total.saturating_sub(collapsed_count).max(1);
                // Seamless dock: zero outer gutter, collapsed flat section header is 30pt.
                let gap_total = 0.0_f32;
                let header_total = collapsed_count as f32 * MIN_SIDEBAR_PANEL_HEIGHT;
                let body_total = (dock_h - gap_total - header_total).max(160.0);
                let share = body_total / expanded_count as f32;
                let mut allocated = 0.0_f32;
                let mut expanded_left = expanded_count;
                let mut active_tab = prefs.active_utility_tab;
                let mut close_id: Option<String> = None;
                let mut pin_id: Option<(String, bool)> = None;
                let mut float_id: Option<(String, bool)> = None;
                let mut move_req: Option<(String, isize)> = None;
                let mut prev_panel: Option<(&'static str, Rect)> = None;
                let mut pending_seams: Vec<(&'static str, &'static str, f32, egui::Rangef)> =
                    Vec::new();

                for (idx, &id) in ordered.iter().enumerate() {
                    if let Some((prev_id, prev_rect)) = prev_panel {
                        pending_seams.push((prev_id, id, prev_rect.bottom(), prev_rect.x_range()));
                    }

                    let mut collapsed = dock.is_collapsed(id);
                    let pinned = dock.is_pinned(id);
                    let can_up = idx > 0;
                    let can_down = idx + 1 < total;

                    // Panels expand to fill the dock; an explicit splitter drag only rebalances
                    // the share between the panels above/below it.
                    let panel_h = if collapsed {
                        None
                    } else {
                        expanded_left = expanded_left.saturating_sub(1);
                        let min_h = MIN_SIDEBAR_PANEL_HEIGHT + 24.0;
                        let h = if expanded_left == 0 {
                            (body_total - allocated).max(min_h)
                        } else {
                            let want = dock.split_height(id).unwrap_or(share);
                            let reserve = expanded_left as f32 * 72.0;
                            want.clamp(min_h, (body_total - allocated - reserve).max(min_h))
                        };
                        allocated += h;
                        Some(h)
                    };

                    let spec = make_panel_spec(id, pinned, false, panel_h, panel_h, &utility_tabs);
                    let out: SidebarPanelOutcome = if id == "history" {
                        sidebar_panel_tabbed(
                            ui,
                            spec,
                            &mut active_tab,
                            &mut collapsed,
                            can_up,
                            can_down,
                            |ui, tab| {
                                if tab == 0 {
                                    render_tool_options_body(
                                        ui,
                                        state,
                                        zoom,
                                        paste_opts,
                                        selection_opts,
                                        paint_opts,
                                        crop_tool,
                                        &mut intents,
                                        semantics,
                                    );
                                } else {
                                    render_history_body(ui, state, &mut intents, semantics);
                                }
                            },
                        )
                    } else {
                        sidebar_panel(ui, spec, &mut collapsed, can_up, can_down, |ui| {
                            render_layers_body(ui, state, layers_ui, &mut intents, semantics)
                        })
                    };
                    prev_panel = Some((id, out.response.rect));
                    prefs.active_utility_tab = active_tab;
                    push_semantic(
                        semantics,
                        format!("panel-{id}"),
                        "panel",
                        if id == "history" {
                            "Tool Options / History"
                        } else {
                            "Layers"
                        },
                        out.response.rect,
                        false,
                    );
                    dock.set_collapsed(id, collapsed);
                    if id == "history" {
                        for (i, rect) in out.tab_rects.iter().enumerate() {
                            if let Some(tab) = utility_tabs.get(i) {
                                push_semantic(
                                    semantics,
                                    format!("utility-tab-{i}"),
                                    "tab",
                                    tab.label,
                                    *rect,
                                    prefs.active_utility_tab == i,
                                );
                            }
                        }
                    }
                    if out.natural_height_pt > 0.0 {
                        dock.record_natural_height(id, out.natural_height_pt);
                    }
                    if out.close_clicked {
                        close_id = Some(id.to_owned());
                    }
                    if out.pin_clicked {
                        pin_id = Some((id.to_owned(), !pinned));
                    }
                    if out.float_toggle_clicked {
                        float_id = Some((id.to_owned(), true));
                    }
                    if out.move_delta != 0 {
                        move_req = Some((id.to_owned(), out.move_delta));
                    }
                }

                // Render Seamless splitter hairlines + overlay hit strips after panels so `(upper.bottom() - lower.top()) == 0`.
                for (prev_id, next_id, seam_y, x_range) in pending_seams {
                    let (dy, reset) = sidebar_seamless_splitter(
                        ui,
                        &format!("right_{prev_id}__{next_id}"),
                        seam_y,
                        x_range,
                    );
                    if reset {
                        dock.clear_split_height(prev_id);
                    } else if dy.abs() > 0.25 {
                        let base_h = dock.split_height(prev_id).unwrap_or(share);
                        let min_h = MIN_SIDEBAR_PANEL_HEIGHT + 24.0;
                        let max_h = (body_total - min_h).max(min_h);
                        let next_h = (base_h + dy).clamp(min_h, max_h);
                        if (next_h - max_h).abs() < 1.0 && dy > 0.0 {
                            dock.clear_split_height(prev_id);
                        } else {
                            dock.set_split_height(prev_id, next_h);
                        }
                    }
                }

                if let Some((mid, delta)) = move_req {
                    dock.move_step(&mid, &ordered, delta);
                }
                if let Some((pid, next_pin)) = pin_id {
                    dock.set_pinned(&pid, next_pin);
                }
                if let Some((fid, next_float)) = float_id {
                    dock.set_floating(&fid, next_float);
                }
                if let Some(cid) = close_id {
                    match cid.as_str() {
                        "layers" => prefs.show_layers_panel = false,
                        "history" => prefs.show_history_panel = false,
                        _ => {}
                    }
                }
                prefs.right_dock = dock;
            },
        );
        Some(panel_resp.rect.width())
    } else {
        None
    };

    // Floating right panels
    if !floating.is_empty() {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let constrain = Rect::from_min_max(
            egui::pos2(screen.left() + 8.0, screen.top() + top_inset_pt + 8.0),
            egui::pos2(
                screen.right() - 8.0,
                screen.bottom() - bottom_inset_pt - 8.0,
            ),
        );
        let mut dock = std::mem::take(&mut prefs.right_dock);
        let mut active_tab = prefs.active_utility_tab;
        for (idx, &id) in floating.iter().enumerate() {
            let mut collapsed = dock.is_collapsed(id);
            let pinned = dock.is_pinned(id);
            let spec = make_panel_spec(id, pinned, true, None, None, &utility_tabs);
            let placement = FloatingPanelPlacement {
                default_pos: egui::pos2(
                    (constrain.right() - 310.0 - idx as f32 * 18.0).max(constrain.left()),
                    constrain.top() + 12.0 + idx as f32 * 28.0,
                ),
                default_width: 296.0,
                min_width: 220.0,
                max_height: (constrain.height() - 24.0).max(200.0),
                constrain_rect: constrain,
            };
            let mut saved = dock.floating_rect(id);
            let out = if id == "history" {
                floating_panel_tabbed(
                    &ctx,
                    spec,
                    &mut active_tab,
                    placement,
                    saved.as_mut(),
                    &mut collapsed,
                    |ui, tab| {
                        if tab == 0 {
                            render_tool_options_body(
                                ui,
                                state,
                                zoom,
                                paste_opts,
                                selection_opts,
                                paint_opts,
                                crop_tool,
                                &mut intents,
                                semantics,
                            );
                        } else {
                            render_history_body(ui, state, &mut intents, semantics);
                        }
                    },
                )
            } else {
                floating_panel(
                    &ctx,
                    spec,
                    placement,
                    saved.as_mut(),
                    &mut collapsed,
                    |ui| render_layers_body(ui, state, layers_ui, &mut intents, semantics),
                )
            };
            prefs.active_utility_tab = active_tab;
            if let Some(r) = saved {
                dock.set_floating_rect(id, r);
            }
            dock.set_collapsed(id, collapsed);
            if id == "history" {
                for (i, rect) in out.tab_rects.iter().enumerate() {
                    if let Some(tab) = utility_tabs.get(i) {
                        push_semantic(
                            semantics,
                            format!("utility-tab-{i}"),
                            "tab",
                            tab.label,
                            *rect,
                            prefs.active_utility_tab == i,
                        );
                    }
                }
            }
            if out.close_clicked {
                match id {
                    "layers" => prefs.show_layers_panel = false,
                    "history" => prefs.show_history_panel = false,
                    _ => {}
                }
            }
            if out.float_toggle_clicked {
                dock.set_floating(id, false);
            }
        }
        prefs.right_dock = dock;
    }

    (docked_w, intents)
}

fn make_panel_spec<'a>(
    id: &'static str,
    pinned: bool,
    floating: bool,
    min_height_pt: Option<f32>,
    max_height_pt: Option<f32>,
    tabs: &'a [SidebarPanelTab<'a>],
) -> SidebarPanelSpec<'a> {
    let chrome = if floating {
        PanelChrome::Card
    } else {
        PanelChrome::Seamless
    };
    match id {
        "layers" => SidebarPanelSpec {
            id,
            title: "Layers",
            icon: Some(Icon::Layers),
            pinned,
            allow_floating: true,
            floating,
            chrome,
            min_height_pt,
            max_height_pt,
            ..Default::default()
        },
        _ => SidebarPanelSpec {
            id,
            title: "History",
            icon: Some(Icon::History),
            tabs,
            pinned,
            allow_floating: true,
            floating,
            chrome,
            min_height_pt,
            max_height_pt,
            ..Default::default()
        },
    }
}

/// Body of the context-sensitive Tool Options tab in the right sidebar.
#[allow(clippy::too_many_arguments)]
fn render_tool_options_body(
    ui: &mut Ui,
    state: &EditorState,
    zoom: f32,
    paste_opts: &mut Option<PasteOptionsState>,
    selection_opts: &mut SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    crop_tool: &mut CropToolState,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    ui.spacing_mut().item_spacing.y = 6.0;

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
            if let Some(doc) = state.active_document()
                && let Some(active_id) = doc.active_layer_id
                && let Some(layer) = doc.layers.iter().find(|l| l.id == active_id)
            {
                ui.label(
                    egui::RichText::new(format!("Layer: {}", layer.name))
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Offset: ({}, {}) px",
                        layer.offset_x, layer.offset_y
                    ))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
                );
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
            } else {
                ui.label(
                    egui::RichText::new("No active layer")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
            }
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
        other => {
            ui.label(
                egui::RichText::new(format!(
                    "{} is disabled (deferred to post-Phase 9)",
                    other.short_name()
                ))
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
            );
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

fn render_layers_body(
    ui: &mut Ui,
    state: &EditorState,
    layers_ui: &mut LayersPanelUiState<'_>,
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
                let row_resp = Frame::new()
                    .fill(bg)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;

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
                                    let lbl_resp = ui
                                        .allocate_ui_with_layout(
                                            Vec2::new(name_w, 20.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                truncated_label(ui, name_rt, name_w);
                                            },
                                        )
                                        .response
                                        .interact(Sense::click_and_drag());
                                    if lbl_resp.drag_started() {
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
                                        intents.push(EditorUiIntent::StartRenameLayer(
                                            layer.id,
                                            layer.name.clone(),
                                        ));
                                    } else if lbl_resp.clicked() {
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
                                },
                            );
                        });
                    })
                    .response;

                // Row background right-click & Alt+Click seam clipping toggle.
                // NOTE: Do NOT call `row_resp.interact(Sense::click())` after rendering children —
                // in egui that registers a clickable widget on top of all child widgets and blocks
                // clicks on Eye, Thumbnails, Link, Name, and Lock.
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

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let add_r = toolbar_icon_button(
            ui,
            Icon::Plus,
            false,
            true,
            "New Empty Layer",
            TOOLBAR_BTN_SIZE,
        );
        push_semantic(
            semantics,
            "btn-layer-add",
            "button",
            "New Layer",
            add_r.rect,
            false,
        );
        if add_r.clicked() {
            intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                name: None,
            }));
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
        ui.label(
            egui::RichText::new(format!(
                "{} step{}",
                doc.history.len(),
                if doc.history.len() == 1 { "" } else { "s" }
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
                            truncated_label(
                                ui,
                                egui::RichText::new(&entry.label)
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(if entry.is_current {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    }),
                                lbl_w,
                            );
                        });
                    })
                    .response
                    .interact(Sense::click());
                push_semantic(
                    semantics,
                    format!("history-step-{}", entry.index),
                    "listitem",
                    &entry.label,
                    resp.rect,
                    entry.is_current,
                );
                if resp.clicked() && !entry.is_current {
                    intents.push(EditorUiIntent::Command(EditorCommand::JumpHistory {
                        index: entry.index,
                    }));
                }
            }
        });

    // Few entries -> the list shrinks to content and this spring takes the remainder; many
    // entries -> the list scrolls and the spring collapses to zero.
    sidebar_spring(ui);
}
