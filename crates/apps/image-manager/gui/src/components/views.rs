//! App-local Virtualized `O(visible)` Manager Content Stage (`Grid` | `List` | `Details`)
//! powered directly by [`comp_egui_kit`] shared cards/rows/tables and [`comp_dir_scan::browser`]
//! filtering & range math.

use std::collections::HashSet;
use std::path::Path;

use comp_dir_scan::browser::{
    GRID_CARD_META_HEIGHT, LIST_ROW_HEIGHT, ThumbSize, compile_filter_regex, entry_kind_label,
    entry_name_matches_filter, format_bytes, format_modified_ms, thumb_card_min_width,
};
use comp_egui_kit::{
    ButtonVariant, DesignTokens, DetailsTableColumn, Icon, ListRowSpec, ThumbnailCardSpec,
    active_palette, button, details_table_header, details_table_row, list_row, thumbnail_card,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ScrollArea, TextureId, Ui};
use manager_protocol::{
    ManagerCommand, ManagerEntry, ManagerSortField, ManagerSortOrder, ManagerState,
    ManagerThumbSize, ManagerViewMode,
};

use super::ManagerUiIntent;

pub fn to_scan_thumb_size(sz: ManagerThumbSize) -> ThumbSize {
    match sz {
        ManagerThumbSize::Xs => ThumbSize::Xs,
        ManagerThumbSize::S => ThumbSize::S,
        ManagerThumbSize::M => ThumbSize::M,
        ManagerThumbSize::L => ThumbSize::L,
        ManagerThumbSize::Xl => ThumbSize::Xl,
    }
}

pub fn entry_icon(entry: &ManagerEntry) -> Icon {
    if entry.is_dir {
        Icon::Folder
    } else if entry.is_image {
        Icon::ImageFile
    } else {
        Icon::Info
    }
}

pub fn filter_entries<'a>(
    state: &'a ManagerState,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> (Vec<&'a ManagerEntry>, bool) {
    let compiled = if use_regex {
        match compile_filter_regex(query, case_sensitive) {
            Ok(re) => re,
            Err(()) => return (Vec::new(), true),
        }
    } else {
        None
    };

    let filtered = state
        .entries
        .iter()
        .filter(|e| {
            entry_name_matches_filter(&e.name, query, case_sensitive, use_regex, compiled.as_ref())
        })
        .collect();
    (filtered, false)
}

fn centered_scroll_offset_for_row(
    ui: &Ui,
    row_sans_spacing: f32,
    total_rows: usize,
    target_row: usize,
    extra_top: f32,
) -> f32 {
    let spacing_y = ui.spacing().item_spacing.y;
    let row_stride = row_sans_spacing + spacing_y;
    let total_h = (row_stride * (total_rows as f32) - spacing_y + extra_top).max(0.0);
    let avail_h = ui.available_height().max(1.0);
    let max_scroll = (total_h - avail_h).max(0.0);
    let target_center_y = extra_top + ((target_row as f32) + 0.5) * row_stride;
    (target_center_y - avail_h * 0.5).clamp(0.0, max_scroll)
}

#[allow(clippy::too_many_arguments)]
pub fn render_manager_stage<F>(
    ui: &mut Ui,
    state: &ManagerState,
    show_thumbnails: bool,
    filtered: &[&ManagerEntry],
    regex_error: bool,
    scroll_to_path: Option<&str>,
    mut resolve_thumb: F,
    semantics: &mut SemanticCollector,
) -> (Vec<usize>, Vec<ManagerUiIntent>)
where
    F: FnMut(&Path, u32) -> Option<(TextureId, [u32; 2])>,
{
    let mut intents = Vec::new();
    let mut visible_indices = Vec::new();
    let pal = active_palette(ui.ctx());
    let selected_set: HashSet<&str> = state.selection.iter().map(String::as_str).collect();
    let target_idx =
        scroll_to_path.and_then(|target| filtered.iter().position(|e| e.path == target));

    if state.entries.is_empty() {
        render_empty_stage_state(
            ui,
            state,
            "manager_empty_stage_scroll",
            "No folder open or folder is empty",
            pal.text_muted,
            true,
            semantics,
            &mut intents,
        );
        return (visible_indices, intents);
    }

    if filtered.is_empty() {
        let (msg, col) = if regex_error {
            ("Invalid regular expression in filter", pal.danger)
        } else {
            ("No files match the active filter", pal.text_muted)
        };
        render_empty_stage_state(
            ui,
            state,
            "manager_filtered_empty_stage_scroll",
            msg,
            col,
            false,
            semantics,
            &mut intents,
        );
        return (visible_indices, intents);
    }

    match state.view_mode {
        ManagerViewMode::Grid => {
            let min_w = thumb_card_min_width(to_scan_thumb_size(state.thumb_size));
            let gap = 10.0_f32;
            let avail_w = (ui.available_width() - 24.0).max(min_w);
            let cols = ((avail_w + gap) / (min_w + gap)).floor().max(1.0) as usize;
            let card_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32)
                .clamp(min_w, 300.0);
            let preview_h = (card_w * 0.72).clamp(84.0, 175.0);
            let card_total_h = preview_h + GRID_CARD_META_HEIGHT - 6.0;
            let req_px = ((card_w * ui.ctx().pixels_per_point()).round() as u32).max(128);
            let total_rows = filtered.len().div_ceil(cols);
            let mut scroll = ScrollArea::vertical()
                .id_salt(("manager_grid_scroll", state.current_folder.as_deref()))
                .auto_shrink([false, false]);
            if let Some(idx) = target_idx {
                let offset = centered_scroll_offset_for_row(
                    ui,
                    card_total_h + gap,
                    total_rows,
                    idx / cols,
                    6.0,
                );
                scroll = scroll.vertical_scroll_offset(offset);
            }

            scroll.show_rows(ui, card_total_h + gap, total_rows, |ui, row_range| {
                ui.add_space(6.0);
                for row_idx in row_range {
                    let start = row_idx * cols;
                    let end = (start + cols).min(filtered.len());
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.spacing_mut().item_spacing.x = gap;
                        for (offset, entry) in filtered[start..end].iter().enumerate() {
                            let entry_idx = start + offset;
                            visible_indices.push(entry_idx);
                            let tex = if entry.is_image && show_thumbnails {
                                resolve_thumb(Path::new(&entry.path), req_px)
                            } else {
                                None
                            };
                            let subtitle_str = if entry.is_dir {
                                None
                            } else {
                                Some(format_bytes(entry.size))
                            };
                            let selected = selected_set.contains(entry.path.as_str());
                            let card_resp = thumbnail_card(
                                ui,
                                ThumbnailCardSpec {
                                    card_width: card_w,
                                    preview_height: preview_h,
                                    label: &entry.name,
                                    subtitle: subtitle_str.as_deref(),
                                    texture: tex,
                                    fallback_icon: entry_icon(entry),
                                    selected,
                                    is_dir: entry.is_dir,
                                },
                            );
                            semantics.record_response(
                                format!("entry-{entry_idx}"),
                                "listitem",
                                &entry.name,
                                &card_resp,
                                selected,
                                Some(entry.path.clone()),
                            );
                            handle_entry_interactions(&card_resp, entry, ui, &mut intents);
                        }
                    });
                    ui.add_space(gap);
                }
            });
        }
        ManagerViewMode::List => {
            let total = filtered.len();
            let mut scroll = ScrollArea::vertical()
                .id_salt(("manager_list_scroll", state.current_folder.as_deref()))
                .auto_shrink([false, false]);
            if let Some(idx) = target_idx {
                let offset = centered_scroll_offset_for_row(ui, LIST_ROW_HEIGHT, total, idx, 0.0);
                scroll = scroll.vertical_scroll_offset(offset);
            }
            scroll.show_rows(ui, LIST_ROW_HEIGHT, total, |ui, row_range| {
                for entry_idx in row_range {
                    visible_indices.push(entry_idx);
                    let entry = filtered[entry_idx];
                    let trailing = if entry.is_dir {
                        None
                    } else {
                        Some(format_bytes(entry.size))
                    };
                    let selected = selected_set.contains(entry.path.as_str());
                    let row_resp = list_row(
                        ui,
                        ListRowSpec {
                            icon: entry_icon(entry),
                            label: &entry.name,
                            trailing: trailing.as_deref(),
                            active: selected,
                            accent_icon: entry.is_dir,
                            height: LIST_ROW_HEIGHT,
                        },
                    );
                    semantics.record_response(
                        format!("entry-{entry_idx}"),
                        "listitem",
                        &entry.name,
                        &row_resp,
                        selected,
                        Some(entry.path.clone()),
                    );
                    handle_entry_interactions(&row_resp, entry, ui, &mut intents);
                }
            });
        }
        ManagerViewMode::Details => {
            let active_field = state.sort_field;
            let is_asc = state.sort_order == ManagerSortOrder::Asc;
            let cols = [
                DetailsTableColumn {
                    label: "Name",
                    fixed_width: None,
                    align_right: false,
                    sorted: (active_field == ManagerSortField::Name).then_some(is_asc),
                },
                DetailsTableColumn {
                    label: "Type",
                    fixed_width: Some(88.0),
                    align_right: false,
                    sorted: (active_field == ManagerSortField::Kind).then_some(is_asc),
                },
                DetailsTableColumn {
                    label: "Size",
                    fixed_width: Some(88.0),
                    align_right: true,
                    sorted: (active_field == ManagerSortField::Size).then_some(is_asc),
                },
                DetailsTableColumn {
                    label: "Modified",
                    fixed_width: Some(136.0),
                    align_right: false,
                    sorted: (active_field == ManagerSortField::Modified).then_some(is_asc),
                },
            ];
            if let Some(col_idx) = details_table_header(ui, &cols) {
                let target_field = match col_idx {
                    0 => ManagerSortField::Name,
                    1 => ManagerSortField::Kind,
                    2 => ManagerSortField::Size,
                    _ => ManagerSortField::Modified,
                };
                if target_field == active_field {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortOrder {
                        order: if is_asc {
                            ManagerSortOrder::Desc
                        } else {
                            ManagerSortOrder::Asc
                        },
                    }));
                } else {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
                        field: target_field,
                    }));
                }
            }

            let row_h = 28.0_f32;
            let total = filtered.len();
            let mut scroll = ScrollArea::vertical()
                .id_salt(("manager_details_scroll", state.current_folder.as_deref()))
                .auto_shrink([false, false]);
            if let Some(idx) = target_idx {
                let offset = centered_scroll_offset_for_row(ui, row_h, total, idx, 0.0);
                scroll = scroll.vertical_scroll_offset(offset);
            }
            scroll.show_rows(ui, row_h, total, |ui, row_range| {
                for entry_idx in row_range {
                    visible_indices.push(entry_idx);
                    let entry = filtered[entry_idx];
                    let selected = selected_set.contains(entry.path.as_str());
                    let kind = entry_kind_label(&entry.name, entry.is_dir, &entry.kind);
                    let size_s = if entry.is_dir {
                        "—".to_owned()
                    } else {
                        format_bytes(entry.size)
                    };
                    let mod_s = format_modified_ms(entry.modified_ms);
                    let resp = details_table_row(
                        ui,
                        entry_icon(entry),
                        entry.is_dir,
                        &[
                            (&entry.name, None, false),
                            (&kind, Some(88.0), false),
                            (&size_s, Some(88.0), true),
                            (&mod_s, Some(136.0), false),
                        ],
                        selected,
                        row_h,
                    );
                    semantics.record_response(
                        format!("entry-{entry_idx}"),
                        "listitem",
                        &entry.name,
                        &resp,
                        selected,
                        Some(entry.path.clone()),
                    );
                    handle_entry_interactions(&resp, entry, ui, &mut intents);
                }
            });
        }
    }

    semantics.push(ViewportSemanticNode {
        id: "manager-stage".to_owned(),
        role: "region".to_owned(),
        label: state
            .current_folder
            .clone()
            .unwrap_or_else(|| "Manager Canvas".to_owned()),
        rect: Some(ui.max_rect()),
        enabled: true,
        selected: false,
        visible: true,
        value: Some(format!(
            "{} items ({})",
            filtered.len(),
            state.view_mode.as_str()
        )),
    });

    (visible_indices, intents)
}

#[allow(clippy::too_many_arguments)]
fn render_empty_stage_state(
    ui: &mut Ui,
    state: &ManagerState,
    id_salt: &str,
    message: &str,
    color: egui::Color32,
    show_open_folder: bool,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ManagerUiIntent>,
) {
    let stage_rect = ui.available_rect_before_wrap();
    ScrollArea::vertical()
        .id_salt((id_salt, state.current_folder.as_deref()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let top_pad =
                ((ui.available_height() - 120.0) * 0.35).clamp(DesignTokens::SPACE_MD, 96.0);
            ui.vertical_centered(|ui| {
                ui.add_space(top_pad);
                ui.label(egui::RichText::new(message).color(color));
                if show_open_folder {
                    ui.add_space(DesignTokens::SPACE_SM);
                    let open_resp = button(
                        ui,
                        "Open Folder",
                        Some(Icon::FolderOpen),
                        ButtonVariant::Primary,
                        true,
                    );
                    semantics.record_response(
                        "btn-empty-open-folder",
                        "button",
                        "Open Folder",
                        &open_resp,
                        false,
                        None,
                    );
                    if open_resp.clicked() {
                        intents.push(ManagerUiIntent::OpenFolderDialogRequested);
                    }
                }
                ui.add_space(DesignTokens::SPACE_MD);
            });
        });
    semantics.push(ViewportSemanticNode {
        id: "manager-stage".to_owned(),
        role: "region".to_owned(),
        label: state
            .current_folder
            .clone()
            .unwrap_or_else(|| "Manager Canvas".to_owned()),
        rect: Some(stage_rect),
        enabled: true,
        selected: false,
        visible: true,
        value: Some(format!("0 items ({})", state.view_mode.as_str())),
    });
}

fn handle_entry_interactions(
    resp: &egui::Response,
    entry: &ManagerEntry,
    ui: &Ui,
    intents: &mut Vec<ManagerUiIntent>,
) {
    if resp.double_clicked() {
        intents.push(ManagerUiIntent::EntryDoubleClicked {
            path: entry.path.clone(),
            is_dir: entry.is_dir,
            is_image: entry.is_image,
        });
    } else if resp.clicked() {
        let (ctrl, shift) = ui.ctx().input(|i| (i.modifiers.command, i.modifiers.shift));
        intents.push(ManagerUiIntent::EntryClicked {
            path: entry.path.clone(),
            ctrl,
            shift,
        });
    }
    if resp.secondary_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        intents.push(ManagerUiIntent::OpenEntryContextMenu {
            path: entry.path.clone(),
            pos,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_to_path_brings_offscreen_selected_entry_into_visible_range() {
        let ctx = egui::Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let mut entries = Vec::with_capacity(120);
        for i in 0..120 {
            entries.push(ManagerEntry {
                name: format!("img_{i:03}.png"),
                path: format!("/tmp/test/img_{i:03}.png"),
                is_dir: false,
                is_image: true,
                size: 1024,
                modified_ms: 0,
                kind: "PNG".to_owned(),
            });
        }
        let target_path = entries[95].path.clone();
        let state = ManagerState {
            current_folder: Some("/tmp/test".to_owned()),
            view_mode: ManagerViewMode::List,
            selection: vec![target_path.clone()],
            entries,
            ..Default::default()
        };
        let filtered: Vec<&ManagerEntry> = state.entries.iter().collect();
        let mut semantics = SemanticCollector::new();
        let mut visible = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (vis, _) = render_manager_stage(
                    ui,
                    &state,
                    true,
                    &filtered,
                    false,
                    Some(target_path.as_str()),
                    |_, _| None,
                    &mut semantics,
                );
                visible = vis;
            },
        );
        out.textures_delta.clear();
        assert!(
            visible.contains(&95),
            "expected row 95 to be scrolled into visible range, got {visible:?}"
        );
    }

    #[test]
    fn empty_folder_card_fills_viewport_and_keeps_open_button_inset() {
        let ctx = egui::Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let state = ManagerState {
            current_folder: Some("/tmp/empty".to_owned()),
            ..Default::default()
        };
        let mut frame_rect = egui::Rect::NOTHING;
        let mut btn_rect = egui::Rect::NOTHING;

        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 500.0),
                )),
                ..Default::default()
            },
            |ui| {
                let mut semantics = SemanticCollector::new();
                frame_rect = egui::Frame::NONE
                    .stroke(egui::Stroke::new(1.0, egui::Color32::GRAY))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        let _ = render_manager_stage(
                            ui,
                            &state,
                            true,
                            &[],
                            false,
                            None,
                            |_, _| None,
                            &mut semantics,
                        );
                    })
                    .response
                    .rect;
                if let Some(n) = semantics
                    .nodes()
                    .iter()
                    .find(|n| n.id == "btn-empty-open-folder")
                {
                    btn_rect = n.rect.unwrap_or(egui::Rect::NOTHING);
                }
            },
        );
        out.textures_delta.clear();
        assert!(
            frame_rect.height() >= 480.0,
            "empty stage wrapper must expand to full height: {frame_rect:?}"
        );
        assert!(
            btn_rect != egui::Rect::NOTHING
                && btn_rect.bottom() <= frame_rect.bottom() - DesignTokens::SPACE_MD,
            "Open Folder button must keep bottom inset >= SPACE_MD from wrapper border: btn={btn_rect:?}, frame={frame_rect:?}"
        );
    }
}
