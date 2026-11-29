//! App-local Left (`Quick Access`, `Explorer`) & Right (`Preview`, `Info`) Sidebars built
//! directly on shared [`comp_egui_kit::sidebar`] (`sidebar_container_side`, `sidebar_panel`,
//! `sidebar_splitter`, `SidebarDockState`) and [`comp_egui_kit`] widgets (`list_row`,
//! `key_value_row`, `truncated_label`, `button`).
//!
//! Both docks share transparent borderless chrome, Pin toggling, `↑/↓` & drag-reorder inside
//! pin groups, inter-panel splitter cover clipping, and session-only panel open/close toggles.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use comp_dir_scan::browser::{format_bytes, format_modified_ms};
use comp_egui_kit::sidebar::MIN_SIDEBAR_PANEL_HEIGHT;
use comp_egui_kit::{
    ButtonVariant, DesignTokens, FloatingPanelPlacement, Icon, ListRowSpec, SidebarDockStyle,
    SidebarPanelOutcome, SidebarPanelSpec, SidebarSide, active_palette, button, floating_panel,
    key_value_row, list_row, section_heading, sidebar_container_side_styled, sidebar_panel,
    sidebar_splitter, sidebar_spring, toolbar_icon_button, truncated_label,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{TextureId, Ui, Vec2};
use manager_protocol::{ManagerCommand, ManagerState, ThumbDiagnostics};

use super::ManagerUiIntent;
use crate::ui_prefs::ManagerUiPrefs;

const LEFT_IDS: [&str; 2] = ["quick_access", "explorer"];
const RIGHT_IDS: [&str; 2] = ["preview", "info"];
const MANAGER_ALLOW_FLOATING_PANELS: bool = true;

#[allow(clippy::too_many_arguments)]
pub fn render_left_sidebar(
    ui: &mut Ui,
    state: &ManagerState,
    prefs: &mut ManagerUiPrefs,
    default_width: f32,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    quick_access_editing: &mut bool,
    expanded_folders: &BTreeSet<String>,
    folder_children: &HashMap<String, Vec<(String, String)>>,
    semantics: &mut SemanticCollector,
) -> (Option<f32>, Vec<ManagerUiIntent>) {
    let mut intents = Vec::new();
    let active: Vec<&str> = LEFT_IDS
        .iter()
        .copied()
        .filter(|&id| match id {
            "quick_access" => prefs.show_quick_access,
            "explorer" => prefs.show_explorer,
            _ => false,
        })
        .collect();
    if active.is_empty() {
        return (None, intents);
    }

    let docked_left = prefs.left_dock.docked_visible_ids(&active);
    let floating_left = prefs.left_dock.floating_visible_ids(&active);

    let mut dragged_id: Option<String> = None;
    let mut drop_hover: Option<(String, bool)> = None;
    let mut drop_commit = false;

    let dock_h = (ui.available_height() - top_inset_pt - bottom_inset_pt).max(120.0);

    let docked_w = if !docked_left.is_empty() {
        let panel_resp = sidebar_container_side_styled(
            ui,
            "manager_left_sidebar",
            SidebarSide::Left,
            SidebarDockStyle::CardTransparent,
            top_inset_pt,
            bottom_inset_pt,
            default_width,
            180.0..=520.0,
            |ui| {
                let mut dock = std::mem::take(&mut prefs.left_dock);
                let ordered = dock.docked_visible_ids(&active);
                let mut move_req: Option<(String, isize)> = None;
                let mut close_id: Option<String> = None;
                let mut pin_id: Option<(String, bool)> = None;
                let mut float_id: Option<(String, bool)> = None;
                let mut card_rects: Vec<(String, egui::Rect)> = Vec::new();

                for (idx, &id) in ordered.iter().enumerate() {
                    if idx > 0 {
                        let prev_id = ordered[idx - 1];
                        let (dy, reset) = sidebar_splitter(ui, &format!("left_{prev_id}__{id}"));
                        if reset {
                            dock.clear_split_height(prev_id);
                        } else if dy.abs() > 0.25 {
                            let base_h = dock
                                .split_height(prev_id)
                                .or_else(|| dock.natural_height(prev_id))
                                .unwrap_or(180.0);
                            let max_h = dock
                                .natural_height(prev_id)
                                .unwrap_or(500.0)
                                .max(MIN_SIDEBAR_PANEL_HEIGHT);
                            let next_h = (base_h + dy).clamp(MIN_SIDEBAR_PANEL_HEIGHT, max_h);
                            if (next_h - max_h).abs() < 1.0 && dy > 0.0 {
                                dock.clear_split_height(prev_id);
                            } else {
                                dock.set_split_height(prev_id, next_h);
                            }
                        }
                    }

                    let mut collapsed = dock.is_collapsed(id);
                    let pinned = dock.is_pinned(id);
                    let has_below = idx + 1 < ordered.len();
                    let split_h = if has_below && !collapsed {
                        dock.split_height(id)
                    } else {
                        None
                    };

                    // Explorer always expands via `sidebar_spring` to fill the remaining height of
                    // the left sidebar while staying strictly inside `dock_h` (no outer scrollbar).
                    let (min_height_pt, max_height_pt) = if id == "explorer" && !collapsed {
                        let used_above = card_rects.iter().map(|(_, r)| r.height()).sum::<f32>()
                            + (idx as f32) * DesignTokens::SPACE_SM;
                        let reserve_below: f32 = ordered[idx + 1..]
                            .iter()
                            .map(|&below_id| {
                                DesignTokens::SPACE_SM
                                    + if dock.is_collapsed(below_id) {
                                        MIN_SIDEBAR_PANEL_HEIGHT + 2.0
                                    } else {
                                        dock.split_height(below_id)
                                            .or_else(|| dock.natural_height(below_id))
                                            .unwrap_or(140.0)
                                    }
                            })
                            .sum();
                        let avail_h = (dock_h - used_above - reserve_below)
                            .max(MIN_SIDEBAR_PANEL_HEIGHT + 24.0);
                        let target_h = split_h.map_or(avail_h, |sh| sh.min(avail_h));
                        (Some(target_h), Some(target_h))
                    } else {
                        (None, split_h)
                    };

                    let spec = match id {
                        "quick_access" => SidebarPanelSpec {
                            id,
                            title: "Quick Access",
                            icon: Some(Icon::Star),
                            has_options: true,
                            options_active: *quick_access_editing,
                            options_tooltip: Some("Edit Quick Access items"),
                            pinned,
                            allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                            floating: false,
                            min_height_pt,
                            max_height_pt,
                            ..Default::default()
                        },
                        _ => SidebarPanelSpec {
                            id,
                            title: "Explorer",
                            icon: Some(Icon::Folder),
                            has_options: true,
                            options_text: Some("/"),
                            options_active: prefs.explorer_show_root,
                            options_tooltip: Some(
                                "Toggle full system folder tree from / (folders only)",
                            ),
                            pinned,
                            allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                            floating: false,
                            min_height_pt,
                            max_height_pt,
                            ..Default::default()
                        },
                    };

                    let outcome: SidebarPanelOutcome = sidebar_panel(
                        ui,
                        spec,
                        &mut collapsed,
                        dock.can_move_step(&ordered, idx, -1),
                        dock.can_move_step(&ordered, idx, 1),
                        |ui| match id {
                            "quick_access" => render_quick_access_body(
                                ui,
                                state,
                                *quick_access_editing,
                                &mut intents,
                            ),
                            _ => render_explorer_body(
                                ui,
                                state,
                                prefs.explorer_show_root,
                                expanded_folders,
                                folder_children,
                                &mut intents,
                            ),
                        },
                    );

                    dock.set_collapsed(id, collapsed);
                    if split_h.is_none() && id != "explorer" {
                        dock.record_natural_height(id, outcome.natural_height_pt);
                    }
                    semantics.push(ViewportSemanticNode {
                        id: format!("panel-{id}"),
                        role: "panel".to_owned(),
                        label: if id == "quick_access" {
                            "Quick Access".to_owned()
                        } else {
                            "Explorer".to_owned()
                        },
                        rect: Some(outcome.response.rect),
                        enabled: true,
                        selected: false,
                        visible: true,
                        value: None,
                    });
                    if id == "explorer" {
                        semantics.push(ViewportSemanticNode {
                            id: "btn-explorer-root-toggle".to_owned(),
                            role: "button".to_owned(),
                            label: "Toggle System Root Folder Tree".to_owned(),
                            rect: outcome.options_rect,
                            enabled: true,
                            selected: prefs.explorer_show_root,
                            visible: true,
                            value: None,
                        });
                    }
                    if outcome.options_clicked {
                        match id {
                            "quick_access" => *quick_access_editing = !*quick_access_editing,
                            "explorer" => intents.push(ManagerUiIntent::ToggleExplorerRoot),
                            _ => {}
                        }
                    }
                    if outcome.float_toggle_clicked {
                        float_id = Some((id.to_owned(), true));
                    }
                    if outcome.pin_clicked {
                        pin_id = Some((id.to_owned(), !pinned));
                    }
                    if outcome.close_clicked {
                        close_id = Some(id.to_owned());
                    }
                    if outcome.move_delta != 0 {
                        move_req = Some((id.to_owned(), outcome.move_delta));
                    }
                    if outcome.header_drag_started {
                        dock.set_dragging_id(Some(id));
                    }
                    if outcome.header_dragging {
                        dragged_id = Some(id.to_owned());
                    }
                    if outcome.header_drag_stopped {
                        drop_commit = true;
                    }
                    card_rects.push((id.to_owned(), outcome.response.rect));
                }

                if let Some((fid, fval)) = float_id {
                    dock.set_floating(&fid, fval);
                    dock.clear_split_height(&fid);
                }
                if let Some((pid, new_pin)) = pin_id {
                    dock.set_pinned(&pid, new_pin);
                    dock.clear_split_height(&pid);
                }
                if let Some((mid, delta)) = move_req {
                    let _ = dock.move_step(&mid, &ordered, delta);
                    dock.clear_split_height(&mid);
                }
                if let Some(cid) = close_id {
                    match cid.as_str() {
                        "quick_access" => prefs.show_quick_access = false,
                        "explorer" => prefs.show_explorer = false,
                        _ => {}
                    }
                }

                if let Some(drag_id) = dragged_id.as_deref().or_else(|| dock.dragging_id())
                    && let Some(ptr) = ui.ctx().pointer_interact_pos()
                {
                    for (cid, crect) in &card_rects {
                        if cid != drag_id && crect.contains(ptr) {
                            let insert_after = ptr.y >= crect.center().y;
                            drop_hover = Some((cid.clone(), insert_after));
                            break;
                        }
                    }
                }
                if let (Some(drag_id), Some((target_id, after))) =
                    (dock.dragging_id().map(str::to_owned), drop_hover.clone())
                    && drop_commit
                {
                    dock.move_relative(&drag_id, &target_id, after);
                }
                if drop_commit {
                    dock.set_dragging_id(None);
                }
                prefs.left_dock = dock;
            },
        );
        Some(panel_resp.rect.width())
    } else {
        None
    };

    if !floating_left.is_empty() {
        let ctx = ui.ctx().clone();
        let vp = ctx.content_rect();
        let constrain_rect = egui::Rect::from_min_max(
            egui::pos2(vp.left() + 8.0, vp.top() + top_inset_pt),
            egui::pos2(
                (vp.right() - 10.0).max(vp.left() + 260.0),
                (vp.bottom() - bottom_inset_pt).max(vp.top() + top_inset_pt + 120.0),
            ),
        );
        let mut stack_y = constrain_rect.top();
        let def_w = default_width.clamp(210.0, constrain_rect.width().max(210.0));
        for &id in &floating_left {
            let mut dock = std::mem::take(&mut prefs.left_dock);
            let mut collapsed = dock.is_collapsed(id);
            let default_pos = egui::pos2(constrain_rect.left(), stack_y);
            let mut rect_slot =
                dock.floating_rect(id)
                    .unwrap_or([default_pos.x, default_pos.y, def_w, 0.0]);
            let spec = match id {
                "quick_access" => SidebarPanelSpec {
                    id,
                    title: "Quick Access",
                    icon: Some(Icon::Star),
                    has_options: true,
                    options_active: *quick_access_editing,
                    options_tooltip: Some("Edit Quick Access items"),
                    allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                    floating: true,
                    ..Default::default()
                },
                _ => SidebarPanelSpec {
                    id,
                    title: "Explorer",
                    icon: Some(Icon::Folder),
                    has_options: true,
                    options_text: Some("/"),
                    options_active: prefs.explorer_show_root,
                    options_tooltip: Some("Toggle full system folder tree from / (folders only)"),
                    allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                    floating: true,
                    ..Default::default()
                },
            };
            let outcome = floating_panel(
                &ctx,
                spec,
                FloatingPanelPlacement {
                    default_pos,
                    default_width: def_w,
                    min_width: 210.0,
                    max_height: constrain_rect.height().max(180.0),
                    constrain_rect,
                },
                Some(&mut rect_slot),
                &mut collapsed,
                |ui| match id {
                    "quick_access" => {
                        render_quick_access_body(ui, state, *quick_access_editing, &mut intents)
                    }
                    _ => render_explorer_body(
                        ui,
                        state,
                        prefs.explorer_show_root,
                        expanded_folders,
                        folder_children,
                        &mut intents,
                    ),
                },
            );
            dock.set_collapsed(id, collapsed);
            dock.record_natural_height(id, outcome.natural_height_pt);
            dock.set_floating_rect(id, rect_slot);
            stack_y = (outcome.response.rect.bottom() + 8.0)
                .min((constrain_rect.bottom() - 96.0).max(constrain_rect.top()));
            if id == "explorer" {
                semantics.push(ViewportSemanticNode {
                    id: "btn-explorer-root-toggle".to_owned(),
                    role: "button".to_owned(),
                    label: "Toggle System Root Folder Tree".to_owned(),
                    rect: outcome.options_rect,
                    enabled: true,
                    selected: prefs.explorer_show_root,
                    visible: true,
                    value: None,
                });
            }
            if outcome.options_clicked {
                match id {
                    "quick_access" => *quick_access_editing = !*quick_access_editing,
                    "explorer" => intents.push(ManagerUiIntent::ToggleExplorerRoot),
                    _ => {}
                }
            }
            if outcome.float_toggle_clicked {
                dock.set_floating(id, false);
            }
            if outcome.close_clicked {
                match id {
                    "quick_access" => prefs.show_quick_access = false,
                    "explorer" => prefs.show_explorer = false,
                    _ => {}
                }
            }
            prefs.left_dock = dock;
        }
    }

    (docked_w, intents)
}

#[allow(clippy::too_many_arguments)]
pub fn render_right_sidebar(
    ui: &mut Ui,
    state: &ManagerState,
    prefs: &mut ManagerUiPrefs,
    default_width: f32,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    preview_tex: Option<(TextureId, [u32; 2])>,
    thumb_diag: &ThumbDiagnostics,
) -> (Option<f32>, Vec<ManagerUiIntent>) {
    let mut intents = Vec::new();
    let active: Vec<&str> = RIGHT_IDS
        .iter()
        .copied()
        .filter(|&id| match id {
            "preview" => prefs.show_preview,
            "info" => prefs.show_info,
            _ => false,
        })
        .collect();
    if active.is_empty() {
        return (None, intents);
    }

    let docked_right = prefs.right_dock.docked_visible_ids(&active);
    let floating_right = prefs.right_dock.floating_visible_ids(&active);

    let mut dragged_id: Option<String> = None;
    let mut drop_hover: Option<(String, bool)> = None;
    let mut drop_commit = false;

    let docked_w = if !docked_right.is_empty() {
        let panel_resp = sidebar_container_side_styled(
            ui,
            "manager_right_sidebar",
            SidebarSide::Right,
            SidebarDockStyle::CardTransparent,
            top_inset_pt,
            bottom_inset_pt,
            default_width,
            210.0..=560.0,
            |ui| {
                let mut dock = std::mem::take(&mut prefs.right_dock);
                let ordered = dock.docked_visible_ids(&active);
                let mut move_req: Option<(String, isize)> = None;
                let mut close_id: Option<String> = None;
                let mut pin_id: Option<(String, bool)> = None;
                let mut float_id: Option<(String, bool)> = None;
                let mut card_rects: Vec<(String, egui::Rect)> = Vec::new();

                for (idx, &id) in ordered.iter().enumerate() {
                    if idx > 0 {
                        let prev_id = ordered[idx - 1];
                        let (dy, reset) = sidebar_splitter(ui, &format!("right_{prev_id}__{id}"));
                        if reset {
                            dock.clear_split_height(prev_id);
                        } else if dy.abs() > 0.25 {
                            let base_h = dock
                                .split_height(prev_id)
                                .or_else(|| dock.natural_height(prev_id))
                                .unwrap_or(210.0);
                            let max_h = dock
                                .natural_height(prev_id)
                                .unwrap_or(500.0)
                                .max(MIN_SIDEBAR_PANEL_HEIGHT);
                            let next_h = (base_h + dy).clamp(MIN_SIDEBAR_PANEL_HEIGHT, max_h);
                            if (next_h - max_h).abs() < 1.0 && dy > 0.0 {
                                dock.clear_split_height(prev_id);
                            } else {
                                dock.set_split_height(prev_id, next_h);
                            }
                        }
                    }

                    let mut collapsed = dock.is_collapsed(id);
                    let pinned = dock.is_pinned(id);
                    let has_below = idx + 1 < ordered.len();
                    let split_h = if has_below && !collapsed {
                        dock.split_height(id)
                    } else {
                        None
                    };

                    let (title, icon) = match id {
                        "preview" => ("Preview", Icon::ImageFile),
                        _ => ("Info & Inspector", Icon::Info),
                    };

                    let outcome: SidebarPanelOutcome = sidebar_panel(
                        ui,
                        SidebarPanelSpec {
                            id,
                            title,
                            icon: Some(icon),
                            has_options: false,
                            pinned,
                            allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                            floating: false,
                            max_height_pt: split_h,
                            ..Default::default()
                        },
                        &mut collapsed,
                        dock.can_move_step(&ordered, idx, -1),
                        dock.can_move_step(&ordered, idx, 1),
                        |ui| match id {
                            "preview" => render_preview_body(ui, state, preview_tex, &mut intents),
                            _ => render_info_body(ui, state, thumb_diag, &mut intents),
                        },
                    );

                    dock.set_collapsed(id, collapsed);
                    if split_h.is_none() {
                        dock.record_natural_height(id, outcome.natural_height_pt);
                    }
                    if outcome.float_toggle_clicked {
                        float_id = Some((id.to_owned(), true));
                    }
                    if outcome.pin_clicked {
                        pin_id = Some((id.to_owned(), !pinned));
                    }
                    if outcome.close_clicked {
                        close_id = Some(id.to_owned());
                    }
                    if outcome.move_delta != 0 {
                        move_req = Some((id.to_owned(), outcome.move_delta));
                    }
                    if outcome.header_drag_started {
                        dock.set_dragging_id(Some(id));
                    }
                    if outcome.header_dragging {
                        dragged_id = Some(id.to_owned());
                    }
                    if outcome.header_drag_stopped {
                        drop_commit = true;
                    }
                    card_rects.push((id.to_owned(), outcome.response.rect));
                }

                if let Some((fid, fval)) = float_id {
                    dock.set_floating(&fid, fval);
                    dock.clear_split_height(&fid);
                }
                if let Some((pid, new_pin)) = pin_id {
                    dock.set_pinned(&pid, new_pin);
                    dock.clear_split_height(&pid);
                }
                if let Some((mid, delta)) = move_req {
                    let _ = dock.move_step(&mid, &ordered, delta);
                    dock.clear_split_height(&mid);
                }
                if let Some(cid) = close_id {
                    match cid.as_str() {
                        "preview" => prefs.show_preview = false,
                        "info" => prefs.show_info = false,
                        _ => {}
                    }
                }

                if let Some(drag_id) = dragged_id.as_deref().or_else(|| dock.dragging_id())
                    && let Some(ptr) = ui.ctx().pointer_interact_pos()
                {
                    for (cid, crect) in &card_rects {
                        if cid != drag_id && crect.contains(ptr) {
                            let insert_after = ptr.y >= crect.center().y;
                            drop_hover = Some((cid.clone(), insert_after));
                            break;
                        }
                    }
                }
                if let (Some(drag_id), Some((target_id, after))) =
                    (dock.dragging_id().map(str::to_owned), drop_hover.clone())
                    && drop_commit
                {
                    dock.move_relative(&drag_id, &target_id, after);
                }
                if drop_commit {
                    dock.set_dragging_id(None);
                }
                prefs.right_dock = dock;
            },
        );
        Some(panel_resp.rect.width())
    } else {
        None
    };

    if !floating_right.is_empty() {
        let ctx = ui.ctx().clone();
        let vp = ctx.content_rect();
        let constrain_rect = egui::Rect::from_min_max(
            egui::pos2(vp.left() + 8.0, vp.top() + top_inset_pt),
            egui::pos2(
                (vp.right() - 10.0).max(vp.left() + 260.0),
                (vp.bottom() - bottom_inset_pt).max(vp.top() + top_inset_pt + 120.0),
            ),
        );
        let mut stack_y = constrain_rect.top();
        let def_w = default_width.clamp(220.0, constrain_rect.width().max(220.0));
        for &id in &floating_right {
            let mut dock = std::mem::take(&mut prefs.right_dock);
            let mut collapsed = dock.is_collapsed(id);
            let default_x = (constrain_rect.right() - def_w).max(constrain_rect.left());
            let default_pos = egui::pos2(default_x, stack_y);
            let mut rect_slot =
                dock.floating_rect(id)
                    .unwrap_or([default_pos.x, default_pos.y, def_w, 0.0]);
            let (title, icon) = match id {
                "preview" => ("Preview", Icon::ImageFile),
                _ => ("Info & Inspector", Icon::Info),
            };
            let outcome = floating_panel(
                &ctx,
                SidebarPanelSpec {
                    id,
                    title,
                    icon: Some(icon),
                    has_options: false,
                    allow_floating: MANAGER_ALLOW_FLOATING_PANELS,
                    floating: true,
                    ..Default::default()
                },
                FloatingPanelPlacement {
                    default_pos,
                    default_width: def_w,
                    min_width: 220.0,
                    max_height: constrain_rect.height().max(180.0),
                    constrain_rect,
                },
                Some(&mut rect_slot),
                &mut collapsed,
                |ui| match id {
                    "preview" => render_preview_body(ui, state, preview_tex, &mut intents),
                    _ => render_info_body(ui, state, thumb_diag, &mut intents),
                },
            );
            dock.set_collapsed(id, collapsed);
            dock.record_natural_height(id, outcome.natural_height_pt);
            dock.set_floating_rect(id, rect_slot);
            stack_y = (outcome.response.rect.bottom() + 8.0)
                .min((constrain_rect.bottom() - 96.0).max(constrain_rect.top()));
            if outcome.float_toggle_clicked {
                dock.set_floating(id, false);
            }
            if outcome.close_clicked {
                match id {
                    "preview" => prefs.show_preview = false,
                    "info" => prefs.show_info = false,
                    _ => {}
                }
            }
            prefs.right_dock = dock;
        }
    }

    (docked_w, intents)
}

fn render_quick_access_body(
    ui: &mut Ui,
    state: &ManagerState,
    editing: bool,
    intents: &mut Vec<ManagerUiIntent>,
) {
    if state.favorites.is_empty() {
        ui.label("No pinned folders yet.");
        return;
    }
    let current = state.current_folder.as_deref();
    let fav_len = state.favorites.len();
    for (idx, fav_path) in state.favorites.iter().enumerate() {
        let label = Path::new(fav_path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(fav_path.as_str());
        let active = current == Some(fav_path.as_str());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let row_w = if editing {
                (ui.available_width() - 66.0).max(56.0)
            } else {
                ui.available_width()
            };
            let resp = ui
                .allocate_ui(Vec2::new(row_w, 26.0), |ui| {
                    list_row(
                        ui,
                        ListRowSpec {
                            icon: Icon::Folder,
                            label,
                            trailing: None,
                            active,
                            accent_icon: active,
                            height: 26.0,
                        },
                    )
                })
                .inner;
            if resp.clicked() {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::OpenFolder {
                    path: fav_path.clone(),
                }));
            }
            if resp.secondary_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                intents.push(ManagerUiIntent::OpenQuickAccessContextMenu {
                    path: fav_path.clone(),
                    pos,
                });
            }

            if editing {
                if toolbar_icon_button(ui, Icon::ArrowUp, false, idx > 0, "Move Up", 20.0).clicked()
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::MoveFavorite {
                        path: fav_path.clone(),
                        up: true,
                    }));
                }
                if toolbar_icon_button(
                    ui,
                    Icon::ArrowDown,
                    false,
                    idx + 1 < fav_len,
                    "Move Down",
                    20.0,
                )
                .clicked()
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::MoveFavorite {
                        path: fav_path.clone(),
                        up: false,
                    }));
                }
                if toolbar_icon_button(
                    ui,
                    Icon::Trash,
                    false,
                    true,
                    "Remove from Quick Access",
                    20.0,
                )
                .clicked()
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::RemoveFavorite {
                        path: fav_path.clone(),
                    }));
                }
            }
        });
    }
}

fn render_explorer_body(
    ui: &mut Ui,
    state: &ManagerState,
    explorer_show_root: bool,
    expanded_folders: &BTreeSet<String>,
    folder_children: &HashMap<String, Vec<(String, String)>>,
    intents: &mut Vec<ManagerUiIntent>,
) {
    if explorer_show_root {
        #[cfg(unix)]
        render_tree_node(
            ui,
            state,
            "/",
            "/",
            0,
            expanded_folders,
            folder_children,
            intents,
        );
        #[cfg(windows)]
        {
            for letter in b'C'..=b'Z' {
                let drv = format!("{}:\\", letter as char);
                if Path::new(&drv).is_dir() {
                    render_tree_node(
                        ui,
                        state,
                        &drv,
                        &drv,
                        0,
                        expanded_folders,
                        folder_children,
                        intents,
                    );
                }
            }
        }
    } else if let Some(root) = &state.root_folder {
        let root_name = Path::new(root)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(root.as_str());
        render_tree_node(
            ui,
            state,
            root,
            root_name,
            0,
            expanded_folders,
            folder_children,
            intents,
        );
    } else {
        ui.label("No folder open.");
    }
    sidebar_spring(ui);
}

#[allow(clippy::too_many_arguments)]
fn render_tree_node(
    ui: &mut Ui,
    state: &ManagerState,
    path: &str,
    name: &str,
    depth: usize,
    expanded_folders: &BTreeSet<String>,
    folder_children: &HashMap<String, Vec<(String, String)>>,
    intents: &mut Vec<ManagerUiIntent>,
) {
    if depth > 24 {
        return;
    }
    let expanded = expanded_folders.contains(path);
    let active = state.current_folder.as_deref() == Some(path);
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width().max(60.0), 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if depth > 0 {
                ui.add_space(depth as f32 * 12.0);
            }
            let exp_icon = if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            if toolbar_icon_button(ui, exp_icon, false, true, "Expand / Collapse", 18.0).clicked() {
                intents.push(ManagerUiIntent::ToggleFolderExpand(path.to_owned()));
            }
            let resp = list_row(
                ui,
                ListRowSpec {
                    icon: if expanded {
                        Icon::FolderOpen
                    } else {
                        Icon::Folder
                    },
                    label: name,
                    trailing: None,
                    active,
                    accent_icon: active,
                    height: 24.0,
                },
            );
            if resp.clicked() {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::Navigate {
                    path: path.to_owned(),
                }));
            }
            if resp.secondary_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                intents.push(ManagerUiIntent::OpenQuickAccessContextMenu {
                    path: path.to_owned(),
                    pos,
                });
            }
        },
    );

    if expanded && let Some(children) = folder_children.get(path) {
        for (child_name, child_path) in children {
            render_tree_node(
                ui,
                state,
                child_path,
                child_name,
                depth + 1,
                expanded_folders,
                folder_children,
                intents,
            );
        }
    }
}

fn render_preview_body(
    ui: &mut Ui,
    state: &ManagerState,
    preview_tex: Option<(TextureId, [u32; 2])>,
    intents: &mut Vec<ManagerUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    let Some(sel) = state.selection_info.as_ref() else {
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("Select an item to preview").color(pal.text_muted));
            ui.add_space(8.0);
        });
        return;
    };

    let avail_w = ui.available_width().max(120.0);
    let box_h = if sel.is_image { 165.0 } else { 96.0 };
    let (box_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, box_h), egui::Sense::hover());
    ui.painter().rect_filled(
        box_rect,
        egui::CornerRadius::same(comp_egui_kit::DesignTokens::RADIUS_SM),
        pal.bg_canvas,
    );

    if sel.is_image
        && let Some((tex_id, [tw, th])) = preview_tex
        && tw > 0
        && th > 0
    {
        let aspect = tw as f32 / th as f32;
        let inner = box_rect.shrink(6.0);
        let draw_sz = if inner.width() / inner.height().max(1.0) > aspect {
            Vec2::new(inner.height() * aspect, inner.height())
        } else {
            Vec2::new(inner.width(), inner.width() / aspect)
        };
        let draw_rect = egui::Rect::from_center_size(inner.center(), draw_sz.min(inner.size()));
        ui.painter().image(
            tex_id,
            draw_rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        let ic = if sel.is_dir {
            Icon::Folder
        } else {
            Icon::ImageFile
        };
        let ic_rect = egui::Rect::from_center_size(box_rect.center(), Vec2::splat(34.0));
        comp_egui_kit::paint_icon(
            ui.painter(),
            ic_rect,
            ic,
            if sel.is_dir {
                pal.accent
            } else {
                pal.text_muted
            },
        );
    }

    ui.add_space(6.0);
    truncated_label(ui, &sel.name, avail_w);
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        if sel.is_image {
            if button(ui, "View", Some(Icon::Viewer), ButtonVariant::Primary, true)
                .on_hover_text("Open in Photon Image Viewer")
                .clicked()
            {
                intents.push(ManagerUiIntent::OpenInViewerRequested(sel.path.clone()));
            }
            if button(
                ui,
                "Open With",
                Some(Icon::ExternalOpen),
                ButtonVariant::Secondary,
                true,
            )
            .clicked()
            {
                intents.push(ManagerUiIntent::OpenWithRequested(sel.path.clone()));
            }
        } else if sel.is_dir {
            if button(
                ui,
                "Open Folder",
                Some(Icon::FolderOpen),
                ButtonVariant::Primary,
                true,
            )
            .clicked()
            {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::Navigate {
                    path: sel.path.clone(),
                }));
            }
        } else {
            if button(
                ui,
                "Open",
                Some(Icon::ExternalOpen),
                ButtonVariant::Primary,
                true,
            )
            .clicked()
            {
                intents.push(ManagerUiIntent::OpenExternallyRequested(sel.path.clone()));
            }
            if button(
                ui,
                "Open With",
                Some(Icon::Settings),
                ButtonVariant::Secondary,
                true,
            )
            .clicked()
            {
                intents.push(ManagerUiIntent::OpenWithRequested(sel.path.clone()));
            }
        }
    });
}

fn render_info_body(
    ui: &mut Ui,
    state: &ManagerState,
    thumb_diag: &ThumbDiagnostics,
    intents: &mut Vec<ManagerUiIntent>,
) {
    let pal = active_palette(ui.ctx());
    if let Some(sel) = state.selection_info.as_ref() {
        section_heading(ui, "Selection Info");
        ui.add_space(4.0);
        key_value_row(ui, "Name", &sel.name);
        key_value_row(ui, "Kind", &sel.kind);
        if !sel.is_dir {
            key_value_row(ui, "Size", &format_bytes(sel.size));
        }
        if let (Some(w), Some(h)) = (sel.width, sel.height) {
            key_value_row(ui, "Dimensions", &format!("{w} × {h}"));
        }
        if sel.modified_ms > 0 {
            key_value_row(ui, "Modified", &format_modified_ms(sel.modified_ms));
        }
        key_value_row(ui, "Path", &sel.path);

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let loc_btn = button(
                ui,
                "Locate in View",
                Some(Icon::Search),
                ButtonVariant::Secondary,
                true,
            )
            .on_hover_text("Scroll to the selected item in the current folder (Ctrl+G)");
            if loc_btn.clicked() {
                intents.push(ManagerUiIntent::LocateSelectedRequested);
            }
            if sel.is_dir {
                let is_fav = state.favorites.iter().any(|f| f == &sel.path);
                let lbl = if is_fav {
                    "Unpin Quick Access"
                } else {
                    "Pin to Quick Access"
                };
                let ic = if is_fav { Icon::PinOff } else { Icon::Star };
                if button(ui, lbl, Some(ic), ButtonVariant::Secondary, true).clicked() {
                    let cmd = if is_fav {
                        ManagerCommand::RemoveFavorite {
                            path: sel.path.clone(),
                        }
                    } else {
                        ManagerCommand::AddFavorite {
                            path: sel.path.clone(),
                        }
                    };
                    intents.push(ManagerUiIntent::Domain(cmd));
                }
            }
        });
    } else {
        ui.label(egui::RichText::new("No selection").color(pal.text_muted));
    }

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(6.0);
    section_heading(ui, "Thumbnail Pipeline");
    ui.add_space(4.0);
    key_value_row(
        ui,
        "RAM Cache",
        &format!(
            "{} ({})",
            format_bytes(thumb_diag.ram_cache_bytes as u64),
            thumb_diag.ram_cache_entries
        ),
    );
    key_value_row(
        ui,
        "GPU Cache",
        &format!(
            "{} ({} tex)",
            format_bytes(thumb_diag.gpu_cache_bytes as u64),
            thumb_diag.gpu_cache_entries
        ),
    );
    key_value_row(
        ui,
        "Disk / Mem Hits",
        &format!("{} / {}", thumb_diag.disk_cache_hits, thumb_diag.cache_hits),
    );
    key_value_row(
        ui,
        "Workers / Queue",
        &format!(
            "{} / {}",
            thumb_diag.active_workers, thumb_diag.queued_requests
        ),
    );
}
