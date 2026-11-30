//! Single-Line Unified Manager Address / View Header Bar & Inline `Ctrl+F` Filter Strip.
//!
//! Address navigation (`Parent`, Breadcrumbs / Path Edit) and right-side view controls ALWAYS
//! share ONE single horizontal row inside the raised central Manager panel (`pal.bg_surface`):
//! as horizontal space narrows, lower-priority view controls collapse progressively 1-by-1 into
//! the inline `...` (`btn-header-overflow`) menu instead of wrapping to two lines.

use comp_dir_scan::browser::{step_thumb_size, thumb_size_label};
use comp_egui_kit::{
    ButtonVariant, DesignTokens, Icon, PopupMenuEntry, PopupMenuItem, PopupMenuOptions,
    SegmentOption, active_palette, breadcrumbs_bar, button, filter_search_bar,
    popup_menu_with_options, segmented_control, sized_button, toolbar_icon_button,
    toolbar_separator_sized,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Align, Frame, Layout, Margin, Pos2, Rect, RichText, Stroke, TextEdit, Ui, Vec2};
use manager_protocol::{
    ManagerCommand, ManagerSortField, ManagerSortOrder, ManagerState, ManagerViewMode,
};

use super::top_bar::from_scan_thumb;
use super::views::to_scan_thumb_size;
use super::{ManagerMenuKind, ManagerUiIntent};

pub struct HeaderRenderOutcome {
    pub intents: Vec<ManagerUiIntent>,
    pub sort_anchor: Option<(Pos2, Rect)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderControl {
    Filter,
    ShowHidden,
    SortField,
    SortOrder,
    Thumbnails,
    ThumbZoom,
    ViewGrid,
    ViewList,
    ViewDetails,
}

const HEADER_GAP: f32 = 3.0;
const HEADER_BTN_SIZE: f32 = 24.0;
const HEADER_SEP_W: f32 = 6.0;
const MIN_ADDRESS_WIDTH: f32 = 148.0;

// Lowest-priority controls collapse first so the address bar never wraps to 2 rows.
const HEADER_DEMOTION_ORDER: [HeaderControl; 9] = [
    HeaderControl::ThumbZoom,
    HeaderControl::SortOrder,
    HeaderControl::ShowHidden,
    HeaderControl::SortField,
    HeaderControl::ViewDetails,
    HeaderControl::ViewList,
    HeaderControl::ViewGrid,
    HeaderControl::Filter,
    HeaderControl::Thumbnails,
];

fn sort_field_label(f: ManagerSortField) -> &'static str {
    match f {
        ManagerSortField::Name => "Name",
        ManagerSortField::Modified => "Modified",
        ManagerSortField::Size => "Size",
        ManagerSortField::Kind => "Type",
    }
}

fn control_width(ctrl: HeaderControl, sort_label: &str) -> f32 {
    match ctrl {
        HeaderControl::SortField => ((sort_label.len() as f32) * 6.8 + 14.0).clamp(64.0, 108.0),
        HeaderControl::ThumbZoom => HEADER_BTN_SIZE * 2.0 + 20.0 + HEADER_GAP * 2.0,
        _ => HEADER_BTN_SIZE,
    }
}

fn controls_cluster_width(hidden: &[HeaderControl], is_grid: bool, sort_label: &str) -> f32 {
    let show = |c: HeaderControl| {
        if matches!(c, HeaderControl::Thumbnails | HeaderControl::ThumbZoom) && !is_grid {
            return false;
        }
        !hidden.contains(&c)
    };
    let g1: Vec<HeaderControl> = [HeaderControl::Filter, HeaderControl::ShowHidden]
        .into_iter()
        .filter(|c| show(*c))
        .collect();
    let g2: Vec<HeaderControl> = [HeaderControl::SortField, HeaderControl::SortOrder]
        .into_iter()
        .filter(|c| show(*c))
        .collect();
    let g3: Vec<HeaderControl> = [HeaderControl::Thumbnails, HeaderControl::ThumbZoom]
        .into_iter()
        .filter(|c| show(*c))
        .collect();
    let g4: Vec<HeaderControl> = [
        HeaderControl::ViewGrid,
        HeaderControl::ViewList,
        HeaderControl::ViewDetails,
    ]
    .into_iter()
    .filter(|c| show(*c))
    .collect();

    let mut groups_w = Vec::new();
    for (g_idx, grp) in [&g1, &g2, &g3, &g4].iter().enumerate() {
        if grp.is_empty() {
            continue;
        }
        let gw: f32 = if g_idx == 3 {
            // Segmented control `[Grid | List | Details]` has zero gaps inside its bordered group.
            (grp.len() as f32) * HEADER_BTN_SIZE
        } else {
            grp.iter()
                .map(|c| control_width(*c, sort_label))
                .sum::<f32>()
                + ((grp.len() - 1) as f32) * HEADER_GAP
        };
        groups_w.push(gw);
    }

    let has_overflow = !hidden.is_empty();
    let mut w = 0.0;
    for (idx, gw) in groups_w.iter().enumerate() {
        if idx > 0 {
            w += HEADER_GAP + HEADER_SEP_W + HEADER_GAP;
        }
        w += *gw;
    }
    if has_overflow {
        if !groups_w.is_empty() {
            w += HEADER_GAP + HEADER_SEP_W + HEADER_GAP;
        }
        w += HEADER_BTN_SIZE;
    }
    w
}

/// Resolve how many controls (`0..=9`) collapse into `btn-header-overflow` so the address bar
/// and remaining controls stay strictly on one horizontal row inside `total_width`.
pub fn resolve_header_overflow_count(
    total_width: f32,
    is_grid: bool,
    sort_label: &str,
) -> (usize, f32) {
    let min_addr = MIN_ADDRESS_WIDTH.min((total_width - 48.0).max(60.0));
    let max_right = (total_width - min_addr - 8.0).max(HEADER_BTN_SIZE);
    for k in 0..=HEADER_DEMOTION_ORDER.len() {
        let hidden = &HEADER_DEMOTION_ORDER[..k];
        let w = controls_cluster_width(hidden, is_grid, sort_label);
        if w <= max_right {
            return (k, w);
        }
    }
    (HEADER_DEMOTION_ORDER.len(), HEADER_BTN_SIZE)
}

#[allow(clippy::too_many_arguments)]
fn render_address_row(
    ui: &mut Ui,
    addr_w: f32,
    state: &ManagerState,
    path_editing: &mut bool,
    folder_input: &mut String,
    request_path_focus: &mut bool,
    intents: &mut Vec<ManagerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let can_up = state
        .current_folder
        .as_deref()
        .is_some_and(|p| std::path::Path::new(p).parent().is_some());
    ui.allocate_ui_with_layout(
        Vec2::new(addr_w, 26.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let up_r = toolbar_icon_button(
                ui,
                Icon::ArrowUp,
                false,
                can_up,
                "Parent Folder (Alt+Up)",
                24.0,
            );
            if up_r.clicked() {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::NavigateUp));
            }
            semantics.record_response(
                "btn-parent-dir",
                "button",
                "Parent Folder (Alt+Up)",
                &up_r,
                false,
                None,
            );

            if *path_editing || state.breadcrumbs.is_empty() {
                let input_w = (ui.available_width() - 62.0).max(60.0);
                let resp = ui.add(
                    TextEdit::singleline(folder_input)
                        .hint_text("/path/to/folder")
                        .desired_width(input_w),
                );
                if *request_path_focus {
                    resp.request_focus();
                    *request_path_focus = false;
                }
                if resp.changed() {
                    intents.push(ManagerUiIntent::FolderInputChanged(folder_input.clone()));
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    intents.push(ManagerUiIntent::SubmitFolderInput);
                }
                if button(ui, "", Some(Icon::Check), ButtonVariant::Primary, true)
                    .on_hover_text("Go to folder (Enter)")
                    .clicked()
                {
                    intents.push(ManagerUiIntent::SubmitFolderInput);
                }
                if !state.breadcrumbs.is_empty()
                    && toolbar_icon_button(ui, Icon::Close, false, true, "Cancel (Esc)", 24.0)
                        .clicked()
                {
                    intents.push(ManagerUiIntent::TogglePathEdit(false));
                }
            } else {
                let labels: Vec<&str> = state.breadcrumbs.iter().map(|c| c.name.as_str()).collect();
                let outcome = breadcrumbs_bar(ui, &labels, true);
                if let Some(idx) = outcome.clicked_index
                    && let Some(crumb) = state.breadcrumbs.get(idx)
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::Navigate {
                        path: crumb.path.clone(),
                    }));
                }
                if outcome.edit_requested {
                    intents.push(ManagerUiIntent::TogglePathEdit(true));
                }
            }
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn render_header_controls(
    ui: &mut Ui,
    state: &ManagerState,
    show_thumbnails: bool,
    filter_bar_open: bool,
    filter_query: &str,
    hidden: &[HeaderControl],
    active_menu: &mut Option<ManagerMenuKind>,
    sort_anchor: &mut Option<(Pos2, Rect)>,
    overflow_anchor: &mut Option<(Pos2, Rect)>,
    intents: &mut Vec<ManagerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let has_folder = state.current_folder.is_some();
    let scan_sz = to_scan_thumb_size(state.thumb_size);
    let is_grid = state.view_mode == ManagerViewMode::Grid;
    let show = |c: HeaderControl| {
        if matches!(c, HeaderControl::Thumbnails | HeaderControl::ThumbZoom) && !is_grid {
            return false;
        }
        !hidden.contains(&c)
    };

    ui.spacing_mut().item_spacing.x = HEADER_GAP;
    let mut need_sep = false;

    // Group 1: Filter & Hidden
    let g1_any = show(HeaderControl::Filter) || show(HeaderControl::ShowHidden);
    if show(HeaderControl::Filter) {
        let filter_active = filter_bar_open || !filter_query.is_empty();
        let fr = toolbar_icon_button(
            ui,
            Icon::Search,
            filter_active,
            has_folder,
            "Filter Files (Ctrl+F)",
            HEADER_BTN_SIZE,
        );
        if fr.clicked() {
            intents.push(ManagerUiIntent::ToggleFilterBar);
        }
        semantics.record_response(
            "btn-filter",
            "button",
            "Filter Files (Ctrl+F)",
            &fr,
            filter_active,
            None,
        );
    }
    if show(HeaderControl::ShowHidden) {
        let hr = toolbar_icon_button(
            ui,
            Icon::Eye,
            state.show_hidden,
            has_folder,
            "Show Hidden Files (Ctrl+H)",
            HEADER_BTN_SIZE,
        );
        if hr.clicked() {
            intents.push(ManagerUiIntent::Domain(ManagerCommand::SetShowHidden {
                show: !state.show_hidden,
            }));
        }
        semantics.record_response(
            "btn-show-hidden",
            "button",
            "Show Hidden Files (Ctrl+H)",
            &hr,
            state.show_hidden,
            None,
        );
    }
    if g1_any {
        need_sep = true;
    }

    // Group 2: Sort Field & Order
    let g2_any = show(HeaderControl::SortField) || show(HeaderControl::SortOrder);
    if g2_any {
        if need_sep {
            toolbar_separator_sized(ui, HEADER_SEP_W, 16.0);
        }
        if show(HeaderControl::SortField) {
            let sort_open = *active_menu == Some(ManagerMenuKind::Sort);
            let sort_lbl = format!("Sort: {}", sort_field_label(state.sort_field));
            let sr = sized_button(
                ui,
                &sort_lbl,
                None,
                if sort_open {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Ghost
                },
                has_folder,
                HEADER_BTN_SIZE,
                7.0,
            )
            .on_hover_text("Sort Field & Direction");
            *sort_anchor = Some((Pos2::new(sr.rect.left(), sr.rect.bottom() + 4.0), sr.rect));
            if sr.clicked() {
                *active_menu = if sort_open {
                    None
                } else {
                    Some(ManagerMenuKind::Sort)
                };
            }
            semantics.record_response(
                "btn-sort",
                "button",
                "Sort Field",
                &sr,
                sort_open,
                Some(sort_field_label(state.sort_field).to_owned()),
            );
        }
        if show(HeaderControl::SortOrder) {
            let order_ic = if state.sort_order == ManagerSortOrder::Asc {
                Icon::SortAsc
            } else {
                Icon::SortDesc
            };
            let or = toolbar_icon_button(
                ui,
                order_ic,
                false,
                has_folder,
                "Toggle Ascending / Descending",
                HEADER_BTN_SIZE,
            );
            if or.clicked() {
                let next = if state.sort_order == ManagerSortOrder::Asc {
                    ManagerSortOrder::Desc
                } else {
                    ManagerSortOrder::Asc
                };
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortOrder {
                    order: next,
                }));
            }
            semantics.record_response(
                "btn-sort-order",
                "button",
                "Toggle Sort Direction",
                &or,
                false,
                None,
            );
        }
        need_sep = true;
    }

    // Group 3: Thumbnail toggle + Thumbnail Zoom (Grid only)
    if show(HeaderControl::Thumbnails) || show(HeaderControl::ThumbZoom) {
        if need_sep {
            toolbar_separator_sized(ui, HEADER_SEP_W, 16.0);
        }
        if show(HeaderControl::Thumbnails) {
            let tip = if show_thumbnails {
                "Hide Image Thumbnails"
            } else {
                "Show Image Thumbnails"
            };
            let tr = toolbar_icon_button(
                ui,
                Icon::ImageFile,
                show_thumbnails,
                has_folder,
                tip,
                HEADER_BTN_SIZE,
            );
            if tr.clicked() {
                intents.push(ManagerUiIntent::ToggleThumbnails);
            }
            semantics.record_response(
                "btn-toggle-thumbnails",
                "button",
                "Toggle Image Thumbnails",
                &tr,
                show_thumbnails,
                None,
            );
        }
        if show(HeaderControl::ThumbZoom) {
            let minus_r = toolbar_icon_button(
                ui,
                Icon::ZoomOut,
                false,
                step_thumb_size(scan_sz, -1).is_some(),
                "Smaller Thumbnails",
                HEADER_BTN_SIZE,
            );
            if minus_r.clicked()
                && let Some(prev) = step_thumb_size(scan_sz, -1)
            {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(prev),
                }));
            }
            semantics.record_response(
                "btn-thumb-smaller",
                "button",
                "Smaller Thumbnails",
                &minus_r,
                false,
                None,
            );

            ui.label(
                RichText::new(thumb_size_label(scan_sz))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );

            let plus_r = toolbar_icon_button(
                ui,
                Icon::ZoomIn,
                false,
                step_thumb_size(scan_sz, 1).is_some(),
                "Larger Thumbnails",
                HEADER_BTN_SIZE,
            );
            if plus_r.clicked()
                && let Some(next) = step_thumb_size(scan_sz, 1)
            {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(next),
                }));
            }
            semantics.record_response(
                "btn-thumb-larger",
                "button",
                "Larger Thumbnails",
                &plus_r,
                false,
                None,
            );
        }
        need_sep = true;
    }

    // Group 4: View Modes (`[Grid | List | Details]` unified bordered segmented control)
    let g4: Vec<(HeaderControl, ManagerViewMode, Icon, &str, &str)> = [
        (
            HeaderControl::ViewGrid,
            ManagerViewMode::Grid,
            Icon::ViewGrid,
            "btn-view-grid",
            "Grid View",
        ),
        (
            HeaderControl::ViewList,
            ManagerViewMode::List,
            Icon::ViewList,
            "btn-view-list",
            "List View",
        ),
        (
            HeaderControl::ViewDetails,
            ManagerViewMode::Details,
            Icon::ViewTable,
            "btn-view-details",
            "Details View",
        ),
    ]
    .into_iter()
    .filter(|(c, _, _, _, _)| show(*c))
    .collect();
    if !g4.is_empty() {
        if need_sep {
            toolbar_separator_sized(ui, HEADER_SEP_W, 16.0);
        }
        let segs: Vec<SegmentOption<'_>> = g4
            .iter()
            .map(|&(_, _, ic, id, tip)| SegmentOption {
                id,
                label: "",
                icon: Some(ic),
                tooltip: tip,
            })
            .collect();
        let sel_idx = g4
            .iter()
            .position(|&(_, m, _, _, _)| state.view_mode == m)
            .unwrap_or(usize::MAX);
        let seg_out = segmented_control(ui, &segs, sel_idx, HEADER_BTN_SIZE);
        for ((_, mode, _, id, tip), &seg_r) in g4.iter().zip(seg_out.item_rects.iter()) {
            semantics.push(ViewportSemanticNode {
                id: (*id).to_owned(),
                role: "button".to_owned(),
                label: (*tip).to_owned(),
                rect: Some(seg_r),
                enabled: true,
                selected: state.view_mode == *mode,
                visible: true,
                value: None,
            });
        }
        if let Some(c_idx) = seg_out.clicked_index
            && let Some(&(_, mode, _, _, _)) = g4.get(c_idx)
        {
            intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
                mode,
            }));
        }
        need_sep = true;
    }

    // Group 5: Inline Overflow Button (`...`) when any right-hand control is collapsed
    if !hidden.is_empty() {
        if need_sep {
            toolbar_separator_sized(ui, HEADER_SEP_W, 16.0);
        }
        let ov_open = *active_menu == Some(ManagerMenuKind::HeaderOverflow);
        let ov_r = toolbar_icon_button(
            ui,
            Icon::MoreHorizontal,
            ov_open,
            true,
            "More View & Sort Controls",
            HEADER_BTN_SIZE,
        );
        *overflow_anchor = Some((
            Pos2::new(ov_r.rect.left(), ov_r.rect.bottom() + 4.0),
            ov_r.rect,
        ));
        if ov_r.clicked() {
            *active_menu = if ov_open {
                None
            } else {
                Some(ManagerMenuKind::HeaderOverflow)
            };
        }
        semantics.record_response(
            "btn-header-overflow",
            "button",
            "More View & Sort Controls",
            &ov_r,
            ov_open,
            None,
        );
    }
}

fn build_header_overflow_entries(
    hidden: &[HeaderControl],
    state: &ManagerState,
    show_thumbnails: bool,
    filter_bar_open: bool,
    filter_query: &str,
) -> Vec<PopupMenuEntry<'static>> {
    let has_folder = state.current_folder.is_some();
    let scan_sz = to_scan_thumb_size(state.thumb_size);
    let mut entries = Vec::new();

    if hidden.contains(&HeaderControl::Filter) {
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-filter",
            label: "Filter Bar",
            shortcut: "Ctrl+F",
            icon: Some(Icon::Search),
            enabled: has_folder,
            danger: false,
            active: filter_bar_open || !filter_query.is_empty(),
        }));
    }
    if hidden.contains(&HeaderControl::ShowHidden) {
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-hidden",
            label: "Show Hidden Files",
            shortcut: "Ctrl+H",
            icon: Some(Icon::Eye),
            enabled: has_folder,
            danger: false,
            active: state.show_hidden,
        }));
    }
    if hidden.contains(&HeaderControl::SortField) {
        for (id, lbl, f) in [
            ("hdr-sort-name", "Sort by Name", ManagerSortField::Name),
            (
                "hdr-sort-modified",
                "Sort by Modified",
                ManagerSortField::Modified,
            ),
            ("hdr-sort-size", "Sort by Size", ManagerSortField::Size),
            ("hdr-sort-kind", "Sort by Type", ManagerSortField::Kind),
        ] {
            entries.push(PopupMenuEntry::Item(PopupMenuItem {
                id,
                label: lbl,
                shortcut: "",
                icon: None,
                enabled: has_folder,
                danger: false,
                active: state.sort_field == f,
            }));
        }
    }
    if hidden.contains(&HeaderControl::SortOrder) {
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-sort-order",
            label: if state.sort_order == ManagerSortOrder::Asc {
                "Sort Descending"
            } else {
                "Sort Ascending"
            },
            shortcut: "",
            icon: Some(if state.sort_order == ManagerSortOrder::Asc {
                Icon::SortDesc
            } else {
                Icon::SortAsc
            }),
            enabled: has_folder,
            danger: false,
            active: false,
        }));
    }
    if state.view_mode == ManagerViewMode::Grid && hidden.contains(&HeaderControl::Thumbnails) {
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-toggle-thumbnails",
            label: if show_thumbnails {
                "Hide Image Thumbnails"
            } else {
                "Show Image Thumbnails"
            },
            shortcut: "",
            icon: Some(Icon::ImageFile),
            enabled: has_folder,
            danger: false,
            active: show_thumbnails,
        }));
    }
    if state.view_mode == ManagerViewMode::Grid && hidden.contains(&HeaderControl::ThumbZoom) {
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-thumb-smaller",
            label: "Smaller Thumbnails",
            shortcut: "",
            icon: Some(Icon::ZoomOut),
            enabled: step_thumb_size(scan_sz, -1).is_some(),
            danger: false,
            active: false,
        }));
        entries.push(PopupMenuEntry::Item(PopupMenuItem {
            id: "hdr-thumb-larger",
            label: "Larger Thumbnails",
            shortcut: "",
            icon: Some(Icon::ZoomIn),
            enabled: step_thumb_size(scan_sz, 1).is_some(),
            danger: false,
            active: false,
        }));
    }
    for (ctrl, mode, id, lbl, ic) in [
        (
            HeaderControl::ViewGrid,
            ManagerViewMode::Grid,
            "hdr-view-grid",
            "Grid View",
            Icon::ViewGrid,
        ),
        (
            HeaderControl::ViewList,
            ManagerViewMode::List,
            "hdr-view-list",
            "List View",
            Icon::ViewList,
        ),
        (
            HeaderControl::ViewDetails,
            ManagerViewMode::Details,
            "hdr-view-details",
            "Details View",
            Icon::ViewTable,
        ),
    ] {
        if hidden.contains(&ctrl) {
            entries.push(PopupMenuEntry::Item(PopupMenuItem {
                id,
                label: lbl,
                shortcut: "",
                icon: Some(ic),
                enabled: true,
                danger: false,
                active: state.view_mode == mode,
            }));
        }
    }
    entries
}

fn dispatch_header_overflow_id(id: &str, state: &ManagerState, intents: &mut Vec<ManagerUiIntent>) {
    let scan_sz = to_scan_thumb_size(state.thumb_size);
    match id {
        "hdr-filter" => intents.push(ManagerUiIntent::ToggleFilterBar),
        "hdr-hidden" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetShowHidden {
            show: !state.show_hidden,
        })),
        "hdr-sort-name" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Name,
        })),
        "hdr-sort-modified" => {
            intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
                field: ManagerSortField::Modified,
            }))
        }
        "hdr-sort-size" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Size,
        })),
        "hdr-sort-kind" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Kind,
        })),
        "hdr-sort-order" => {
            let next = if state.sort_order == ManagerSortOrder::Asc {
                ManagerSortOrder::Desc
            } else {
                ManagerSortOrder::Asc
            };
            intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortOrder {
                order: next,
            }));
        }
        "hdr-toggle-thumbnails" => intents.push(ManagerUiIntent::ToggleThumbnails),
        "hdr-thumb-smaller" => {
            if let Some(prev) = step_thumb_size(scan_sz, -1) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(prev),
                }));
            }
        }
        "hdr-thumb-larger" => {
            if let Some(next) = step_thumb_size(scan_sz, 1) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(next),
                }));
            }
        }
        "hdr-view-grid" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::Grid,
        })),
        "hdr-view-list" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::List,
        })),
        "hdr-view-details" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::Details,
        })),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_nav_and_filter_bar(
    ui: &mut Ui,
    state: &ManagerState,
    path_editing: &mut bool,
    folder_input: &mut String,
    request_path_focus: &mut bool,
    filter_bar_open: bool,
    filter_query: &mut String,
    filter_case_sensitive: &mut bool,
    filter_regex: &mut bool,
    request_filter_focus: &mut bool,
    shown_count: usize,
    total_count: usize,
    regex_error: bool,
    show_thumbnails: bool,
    active_menu: &mut Option<ManagerMenuKind>,
    semantics: &mut SemanticCollector,
) -> HeaderRenderOutcome {
    let mut intents = Vec::new();
    let mut sort_anchor = None;
    let mut overflow_anchor = None;
    let pal = active_palette(ui.ctx());
    let is_grid = state.view_mode == ManagerViewMode::Grid;
    let sort_lbl = format!("Sort: {}", sort_field_label(state.sort_field));
    let mut demoted_hidden: Vec<HeaderControl> = Vec::new();

    let prev_menu = *active_menu;

    let hdr_resp = Frame::NONE
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            let total_w = ui.available_width().max(120.0);
            let (demote_cnt, right_w) = resolve_header_overflow_count(total_w, is_grid, &sort_lbl);
            demoted_hidden = HEADER_DEMOTION_ORDER[..demote_cnt].to_vec();

            ui.allocate_ui_with_layout(
                Vec2::new(total_w, 26.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let addr_w = (total_w - right_w - 8.0).max(80.0);
                    render_address_row(
                        ui,
                        addr_w,
                        state,
                        path_editing,
                        folder_input,
                        request_path_focus,
                        &mut intents,
                        semantics,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(right_w.min(ui.available_width()), 26.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                render_header_controls(
                                    ui,
                                    state,
                                    show_thumbnails,
                                    filter_bar_open,
                                    filter_query,
                                    &demoted_hidden,
                                    active_menu,
                                    &mut sort_anchor,
                                    &mut overflow_anchor,
                                    &mut intents,
                                    semantics,
                                );
                            },
                        );
                    });
                },
            );
        });

    if *active_menu == Some(ManagerMenuKind::HeaderOverflow)
        && !demoted_hidden.is_empty()
        && let Some((anchor, trig_rect)) = overflow_anchor
    {
        let toggled_in_row = *active_menu != prev_menu;
        let entries = build_header_overflow_entries(
            &demoted_hidden,
            state,
            show_thumbnails,
            filter_bar_open,
            filter_query,
        );
        let mut open = true;
        let ov_out = popup_menu_with_options(
            ui.ctx(),
            "manager_header_overflow",
            anchor,
            &entries,
            &mut open,
            PopupMenuOptions {
                trigger_rect: Some(trig_rect),
                trailing_check: true,
                stay_open_ids: &["hdr-toggle-filter", "hdr-show-hidden"],
            },
        );
        if let Some(clicked_id) = ov_out.clicked_id {
            dispatch_header_overflow_id(&clicked_id, state, &mut intents);
        }
        if !open && !toggled_in_row {
            *active_menu = None;
        }
    } else if *active_menu == Some(ManagerMenuKind::HeaderOverflow) && demoted_hidden.is_empty() {
        *active_menu = None;
    }

    let hr = hdr_resp.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(hr.left() + 1.0, hr.bottom()),
            Pos2::new(hr.right() - 1.0, hr.bottom()),
        ],
        Stroke::new(1.0, pal.border.gamma_multiply(0.75)),
    );

    if filter_bar_open {
        let count_text = if regex_error {
            "Invalid regex".to_owned()
        } else {
            format!("{shown_count} / {total_count}")
        };
        let req_f = *request_filter_focus;
        *request_filter_focus = false;
        let f_out = filter_search_bar(
            ui,
            "manager-filter",
            filter_query,
            filter_case_sensitive,
            filter_regex,
            &count_text,
            regex_error,
            req_f,
        );
        if f_out.changed {
            intents.push(ManagerUiIntent::FilterQueryChanged(filter_query.clone()));
        }
        if f_out.clear_or_close {
            intents.push(ManagerUiIntent::ClearOrCloseFilter);
        }
        let fr_y = ui.cursor().top();
        ui.painter().line_segment(
            [
                Pos2::new(hr.left() + 1.0, fr_y),
                Pos2::new(hr.right() - 1.0, fr_y),
            ],
            Stroke::new(1.0, pal.border.gamma_multiply(0.75)),
        );
    }

    HeaderRenderOutcome {
        intents,
        sort_anchor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_toggle_stays_inline_longer_than_zoom_and_is_grid_only() {
        // The visibility toggle is the last control demoted so it remains beside the address bar.
        assert_eq!(
            HEADER_DEMOTION_ORDER.last(),
            Some(&HeaderControl::Thumbnails)
        );

        let filter_hidden = [HeaderControl::Filter];
        let with_toggle = controls_cluster_width(&filter_hidden, true, "Sort: Name");
        let without_toggle = controls_cluster_width(
            &[HeaderControl::Filter, HeaderControl::Thumbnails],
            true,
            "Sort: Name",
        );
        assert!(
            with_toggle > without_toggle,
            "toggle must contribute its button width to the header cluster"
        );

        let list_width = controls_cluster_width(&filter_hidden, false, "Sort: Name");
        assert!(
            with_toggle > list_width,
            "thumbnail controls are Grid-only and must not consume width in List/Details"
        );
    }

    #[test]
    fn address_bar_collapses_controls_single_line_without_wrapping() {
        let (k_wide, _) = resolve_header_overflow_count(760.0, true, "Sort: Name");
        assert_eq!(
            k_wide, 0,
            "wide row should keep all header controls visible"
        );

        let (k_narrow, right_w) = resolve_header_overflow_count(360.0, true, "Sort: Name");
        assert!(
            k_narrow > 0,
            "narrow row must collapse controls into overflow"
        );
        assert!(
            360.0 - right_w - 8.0 >= MIN_ADDRESS_WIDTH,
            "remaining width must leave space for breadcrumbs on the same line (right_w={right_w})"
        );
    }
}
