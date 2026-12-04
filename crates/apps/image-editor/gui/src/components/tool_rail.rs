//! Left Tool Rail with tool groups, flyouts, and Foreground/Background color controls.
//!
//! Unimplemented post-Phase 9 tools are explicitly disabled with clear tooltips —
//! no fake functionality is created.

use std::collections::HashMap;

use comp_egui_kit::{
    Icon, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, active_palette, paint_icon,
    popup_menu_with_options, toolbar_icon_button,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{EditorCommand, EditorState, EditorTool, TransformTargetKind};
use egui::{Color32, Context, CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::{
    ColorPickerTarget, EditorUiIntent, ShapeKind, ShapeToolOptions, TOOLBAR_BTN_SIZE,
    TransformMode, push_semantic,
};

#[derive(Debug, Clone, Copy)]
struct ToolGroup {
    id: &'static str,
    primary: EditorTool,
    members: &'static [EditorTool],
}

const TOOL_GROUPS: [ToolGroup; 14] = [
    ToolGroup {
        id: "grp-select",
        primary: EditorTool::ObjectSelect,
        members: &[EditorTool::ObjectSelect],
    },
    ToolGroup {
        id: "grp-marquee",
        primary: EditorTool::SelectRect,
        members: &[EditorTool::SelectRect, EditorTool::SelectEllipse],
    },
    ToolGroup {
        id: "grp-lasso",
        primary: EditorTool::SelectLasso,
        members: &[
            EditorTool::SelectLasso,
            EditorTool::SelectPolyLasso,
            EditorTool::SelectMagneticLasso,
        ],
    },
    ToolGroup {
        id: "grp-wand",
        primary: EditorTool::SelectMagicWand,
        members: &[EditorTool::SelectMagicWand],
    },
    ToolGroup {
        id: "grp-crop",
        primary: EditorTool::Crop,
        members: &[EditorTool::Crop],
    },
    ToolGroup {
        id: "grp-paint",
        primary: EditorTool::Brush,
        members: &[EditorTool::Brush, EditorTool::Eraser],
    },
    ToolGroup {
        id: "grp-fill",
        primary: EditorTool::PaintBucket,
        members: &[EditorTool::PaintBucket, EditorTool::Gradient],
    },
    ToolGroup {
        id: "grp-retouch",
        primary: EditorTool::Liquify,
        members: &[EditorTool::Liquify],
    },
    ToolGroup {
        id: "grp-sample",
        primary: EditorTool::Eyedropper,
        members: &[EditorTool::Eyedropper],
    },
    ToolGroup {
        id: "grp-path",
        primary: EditorTool::Pen,
        members: &[EditorTool::Pen, EditorTool::PathSelect],
    },
    ToolGroup {
        id: "grp-text",
        primary: EditorTool::Text,
        members: &[EditorTool::Text],
    },
    ToolGroup {
        id: "grp-shape",
        primary: EditorTool::Shape,
        members: &[EditorTool::Shape],
    },
    ToolGroup {
        id: "grp-transform",
        primary: EditorTool::Move,
        members: &[],
    },
    ToolGroup {
        id: "grp-nav",
        primary: EditorTool::Hand,
        members: &[EditorTool::Hand, EditorTool::Zoom],
    },
];

pub fn tool_icon(tool: EditorTool) -> Icon {
    match tool {
        EditorTool::Move => Icon::Move,
        EditorTool::ObjectSelect => Icon::ObjectSelect,
        EditorTool::Hand => Icon::Hand,
        EditorTool::Zoom => Icon::ZoomIn,
        EditorTool::SelectRect => Icon::SelectRect,
        EditorTool::SelectEllipse => Icon::SelectEllipse,
        EditorTool::SelectLasso => Icon::Lasso,
        EditorTool::SelectPolyLasso => Icon::PolyLasso,
        EditorTool::SelectMagneticLasso => Icon::MagneticLasso,
        EditorTool::SelectMagicWand => Icon::MagicWand,
        EditorTool::Crop => Icon::Crop,
        EditorTool::Brush => Icon::Brush,
        EditorTool::Eraser => Icon::Eraser,
        EditorTool::PaintBucket => Icon::PaintBucket,
        EditorTool::Gradient => Icon::Gradient,
        EditorTool::Liquify => Icon::Liquify,
        EditorTool::Eyedropper => Icon::Eyedropper,
        EditorTool::Text => Icon::Text,
        EditorTool::Shape => Icon::Shape,
        EditorTool::Pen => Icon::PenTool,
        EditorTool::PathSelect => Icon::DirectSelect,
    }
}

const HOLD_FLYOUT_SECS: f64 = 0.25;

fn shape_kind_icon(kind: ShapeKind) -> Icon {
    match kind {
        ShapeKind::Rect => Icon::ShapeRect,
        ShapeKind::Ellipse => Icon::ShapeEllipse,
        ShapeKind::Polygon => Icon::ShapePolygon,
        ShapeKind::Star => Icon::ShapeStar,
        ShapeKind::Line => Icon::ShapeLine,
    }
}

/// Shortcut key per group for `Shift+<key>` cycling.
fn group_key(id: &str) -> Option<egui::Key> {
    match id {
        "grp-select" => Some(egui::Key::V),
        "grp-marquee" => Some(egui::Key::M),
        "grp-lasso" => Some(egui::Key::L),
        "grp-wand" => Some(egui::Key::W),
        "grp-crop" => Some(egui::Key::C),
        "grp-paint" => Some(egui::Key::B),
        "grp-fill" => Some(egui::Key::G),
        "grp-sample" => Some(egui::Key::I),
        "grp-path" => Some(egui::Key::P),
        "grp-text" => Some(egui::Key::T),
        "grp-shape" => Some(egui::Key::U),
        "grp-nav" => Some(egui::Key::H),
        _ => None,
    }
}

/// Rail outer panel width for the 1-column / 2-column layouts.
pub fn rail_panel_width(two_columns: bool) -> f32 {
    if two_columns { 76.0 } else { 48.0 }
}

#[allow(clippy::too_many_arguments)]
pub fn render_tool_rail(
    ctx: &Context,
    ui: &mut Ui,
    state: &EditorState,
    two_columns: &mut bool,
    shape_opts: &mut ShapeToolOptions,
    active_transform_mode: Option<TransformMode>,
    last_transform_mode: &mut TransformMode,
    last_tool_per_group: &mut HashMap<&'static str, EditorTool>,
    open_flyout_group: &mut Option<&'static str>,
    flyout_anchor: &mut Option<(Pos2, Rect)>,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ctx);
    let rail_rect = ui.max_rect();

    for grp in TOOL_GROUPS {
        if grp.members.contains(&state.active_tool) {
            last_tool_per_group.insert(grp.id, state.active_tool);
        }
    }

    // Shift+<key> cycles the members of a group.
    if !ctx.egui_wants_keyboard_input() {
        let (shift, other_mods) = ctx.input(|i| {
            (
                i.modifiers.shift,
                i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command,
            )
        });
        if shift && !other_mods {
            if ctx.input(|i| i.key_pressed(egui::Key::U)) {
                let idx = ShapeKind::ALL
                    .iter()
                    .position(|&k| k == shape_opts.kind)
                    .unwrap_or(0);
                shape_opts.kind = ShapeKind::ALL[(idx + 1) % ShapeKind::ALL.len()];
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Shape,
                }));
            }
            for grp in TOOL_GROUPS {
                if grp.id == "grp-shape" {
                    continue;
                }
                if grp.members.len() > 1
                    && let Some(key) = group_key(grp.id)
                    && ctx.input(|i| i.key_pressed(key))
                {
                    let cur = last_tool_per_group
                        .get(grp.id)
                        .copied()
                        .unwrap_or(grp.primary);
                    let idx = grp.members.iter().position(|&t| t == cur).unwrap_or(0);
                    let n = grp.members.len();
                    for step in 1..=n {
                        let cand = grp.members[(idx + step) % n];
                        if cand.is_implemented_phase9() {
                            intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                                tool: cand,
                            }));
                            break;
                        }
                    }
                }
            }
        }
    }

    let hold_flag_id = egui::Id::unique("tool_rail_hold_opened");

    Frame::NONE
        .inner_margin(Margin::symmetric(5, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;

                // Compact 1-col / 2-col toggle.
                let (tog_rect, tog_resp) =
                    ui.allocate_exact_size(Vec2::new(TOOLBAR_BTN_SIZE, 14.0), Sense::click());
                let tog_col = if tog_resp.hovered() {
                    pal.text_primary
                } else {
                    pal.text_muted
                };
                ui.painter().text(
                    tog_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if *two_columns { "\u{00AB}" } else { "\u{00BB}" },
                    egui::FontId::proportional(14.0),
                    tog_col,
                );
                let tog_resp = tog_resp.on_hover_text(if *two_columns {
                    "Tools: 1 Column"
                } else {
                    "Tools: 2 Columns"
                });
                push_semantic(
                    semantics,
                    "btn-tool-rail-columns".to_owned(),
                    "button",
                    "tool-rail-columns".to_owned(),
                    tog_rect,
                    *two_columns,
                );
                if tog_resp.clicked() {
                    *two_columns = !*two_columns;
                }

                let mut draw_group = |ui: &mut Ui, grp: ToolGroup| {
                    let active_in_group = if grp.id == "grp-transform" {
                        EditorTool::Move
                    } else if grp.members.contains(&state.active_tool) {
                        state.active_tool
                    } else {
                        last_tool_per_group
                            .get(grp.id)
                            .copied()
                            .unwrap_or(grp.primary)
                    };
                    let is_selected = if grp.id == "grp-transform" {
                        active_transform_mode.is_some()
                    } else {
                        active_transform_mode.is_none() && grp.members.contains(&state.active_tool)
                    };
                    let any_implemented = grp.id == "grp-transform"
                        || grp.members.iter().any(|t| t.is_implemented_phase9());
                    let has_flyout =
                        grp.members.len() > 1 || grp.id == "grp-shape" || grp.id == "grp-transform";

                    let tooltip = if grp.id == "grp-transform" {
                        format!(
                            "{} (Right-click or hold for transform modes)",
                            active_transform_mode
                                .unwrap_or(*last_transform_mode)
                                .label()
                        )
                    } else if grp.id == "grp-path" {
                        format!(
                            "{} (P; Right-click or hold for path tools)",
                            active_in_group.short_name()
                        )
                    } else if grp.id == "grp-select" {
                        "Select (V) — objects and layers".to_owned()
                    } else if grp.id == "grp-shape" {
                        format!(
                            "{} Tool (U) — Right-click or hold for shapes",
                            shape_opts.kind.label()
                        )
                    } else if has_flyout {
                        format!(
                            "{} (Right-click or hold for group)",
                            active_in_group.label()
                        )
                    } else {
                        active_in_group.label().to_owned()
                    };

                    let rail_icon = if grp.id == "grp-shape" {
                        shape_kind_icon(shape_opts.kind)
                    } else if grp.id == "grp-transform" {
                        Icon::FreeTransform
                    } else {
                        tool_icon(active_in_group)
                    };

                    let resp = toolbar_icon_button(
                        ui,
                        rail_icon,
                        is_selected,
                        any_implemented,
                        &tooltip,
                        TOOLBAR_BTN_SIZE,
                    );

                    if has_flyout {
                        let br = resp.rect.right_bottom() - Vec2::new(2.0, 2.0);
                        let tri_col = if any_implemented {
                            pal.text_muted
                        } else {
                            pal.border_strong
                        };
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![Pos2::new(br.x - 4.0, br.y), Pos2::new(br.x, br.y - 4.0), br],
                            tri_col,
                            Stroke::NONE,
                        ));
                    }

                    push_semantic(
                        semantics,
                        format!("tool-{}", grp.id),
                        "button",
                        active_in_group.short_name(),
                        resp.rect,
                        is_selected,
                    );

                    let anchor_here = (
                        Pos2::new(rail_rect.right() + 4.0, resp.rect.top()),
                        resp.rect,
                    );

                    // Left-click-and-hold opens the flyout.
                    if has_flyout && resp.is_pointer_button_down_on() {
                        let held = ctx.input(|i| {
                            i.pointer
                                .press_start_time()
                                .map(|t| i.time - t)
                                .unwrap_or(0.0)
                        });
                        if held >= HOLD_FLYOUT_SECS {
                            if *open_flyout_group != Some(grp.id) {
                                *open_flyout_group = Some(grp.id);
                                *flyout_anchor = Some(anchor_here);
                                ctx.data_mut(|d| d.insert_temp(hold_flag_id, true));
                            }
                        } else {
                            ctx.request_repaint_after(std::time::Duration::from_millis(
                                ((HOLD_FLYOUT_SECS - held) * 1000.0) as u64 + 5,
                            ));
                        }
                    }

                    if resp.clicked() {
                        let was_hold =
                            ctx.data_mut(|d| d.get_temp::<bool>(hold_flag_id)) == Some(true);
                        if was_hold {
                            ctx.data_mut(|d| d.remove_temp::<bool>(hold_flag_id));
                        } else if grp.id == "grp-transform" {
                            intents.push(EditorUiIntent::BeginFreeTransform {
                                mode: active_transform_mode.unwrap_or(*last_transform_mode),
                                target: TransformTargetKind::ActiveLayerOrSelection,
                            });
                        } else if any_implemented && active_in_group.is_implemented_phase9() {
                            intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                                tool: active_in_group,
                            }));
                        }
                    }
                    if has_flyout && resp.secondary_clicked() {
                        if *open_flyout_group == Some(grp.id) {
                            *open_flyout_group = None;
                        } else {
                            *open_flyout_group = Some(grp.id);
                            *flyout_anchor = Some(anchor_here);
                        }
                    }
                };

                if *two_columns {
                    egui::Grid::new("tool_rail_grid")
                        .num_columns(2)
                        .spacing(Vec2::new(6.0, 4.0))
                        .show(ui, |ui| {
                            for (n, grp) in TOOL_GROUPS.iter().enumerate() {
                                draw_group(ui, *grp);
                                if n % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                        });
                } else {
                    for grp in TOOL_GROUPS {
                        draw_group(ui, grp);
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

                // Foreground / Background color swatches
                let (swatch_rect, _) =
                    ui.allocate_exact_size(Vec2::new(32.0, 32.0), Sense::hover());
                let bg_rect = Rect::from_min_size(
                    swatch_rect.left_top() + Vec2::new(11.0, 11.0),
                    Vec2::splat(19.0),
                );
                let fg_rect = Rect::from_min_size(
                    swatch_rect.left_top() + Vec2::new(2.0, 2.0),
                    Vec2::splat(19.0),
                );

                let bg_c = Color32::from_rgba_unmultiplied(
                    state.bg_color[0],
                    state.bg_color[1],
                    state.bg_color[2],
                    255,
                );
                let fg_c = Color32::from_rgba_unmultiplied(
                    state.fg_color[0],
                    state.fg_color[1],
                    state.fg_color[2],
                    255,
                );

                ui.painter().rect(
                    bg_rect,
                    CornerRadius::same(3),
                    bg_c,
                    Stroke::new(1.0, pal.border_strong),
                    egui::StrokeKind::Middle,
                );
                ui.painter().rect(
                    fg_rect,
                    CornerRadius::same(3),
                    fg_c,
                    Stroke::new(1.5, pal.text_primary),
                    egui::StrokeKind::Middle,
                );

                let fg_resp = ui.interact(fg_rect, ui.scope_id().with("fg_swatch"), Sense::click());
                if fg_resp
                    .on_hover_text("Foreground Color (Click for Quick Color)")
                    .clicked()
                {
                    intents.push(EditorUiIntent::ToggleQuickColorPopover {
                        target: Some(ColorPickerTarget::Foreground),
                        anchor: Pos2::new(fg_rect.right() + 12.0, fg_rect.top() - 120.0),
                    });
                }
                let bg_resp = ui.interact(bg_rect, ui.scope_id().with("bg_swatch"), Sense::click());
                if bg_resp
                    .on_hover_text("Background Color (Click for Quick Color)")
                    .clicked()
                {
                    intents.push(EditorUiIntent::ToggleQuickColorPopover {
                        target: Some(ColorPickerTarget::Background),
                        anchor: Pos2::new(bg_rect.right() + 12.0, bg_rect.top() - 120.0),
                    });
                }

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let (swap_r, swap_resp) =
                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                    paint_icon(
                        ui.painter(),
                        swap_r,
                        Icon::SwapColors,
                        if swap_resp.hovered() {
                            pal.text_primary
                        } else {
                            pal.text_muted
                        },
                    );
                    if swap_resp.on_hover_text("Swap FG/BG (X)").clicked() {
                        intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
                    }

                    let reset_resp = ui
                        .add(
                            egui::Label::new(
                                egui::RichText::new("D").size(10.0).color(pal.text_muted),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_text("Reset Default Colors (D)");
                    if reset_resp.clicked() {
                        intents.push(EditorUiIntent::Command(EditorCommand::ResetColors));
                    }
                });

                ui.add_space(6.0);
                let qm_active = state.quick_mask_mode;
                let qm_resp = toolbar_icon_button(
                    ui,
                    Icon::Mask,
                    qm_active,
                    true,
                    "Edit in Quick Mask Mode (Q)",
                    TOOLBAR_BTN_SIZE,
                );
                push_semantic(
                    semantics,
                    "tool-quick-mask",
                    "button",
                    "Quick Mask Mode",
                    qm_resp.rect,
                    qm_active,
                );
                if qm_resp.clicked() {
                    intents.push(EditorUiIntent::Command(EditorCommand::ToggleQuickMask));
                }
            });
        });

    if let Some(grp_id) = *open_flyout_group
        && let Some(grp) = TOOL_GROUPS.iter().find(|g| g.id == grp_id)
        && let Some((pos, trigger_rect)) = *flyout_anchor
    {
        let mut is_open = true;
        let mut shape_entries = Vec::new();
        let mut transform_entries = Vec::new();
        let entries: Vec<PopupMenuEntry<'_>> = if grp.id == "grp-transform" {
            let has_doc = state.active_document().is_some();
            transform_entries.extend(
                [
                    (
                        "transform-free",
                        "Free Transform (Ctrl+T)",
                        TransformMode::Free,
                    ),
                    ("transform-scale", "Scale", TransformMode::Scale),
                    ("transform-rotate", "Rotate", TransformMode::Rotate),
                    ("transform-skew", "Skew", TransformMode::Skew),
                    ("transform-distort", "Distort", TransformMode::Distort),
                    (
                        "transform-perspective",
                        "Perspective",
                        TransformMode::Perspective,
                    ),
                    ("transform-warp", "Warp (Mesh)", TransformMode::Warp),
                ]
                .into_iter()
                .map(|(id, label, mode)| {
                    PopupMenuEntry::Item(PopupMenuItem {
                        id,
                        label,
                        shortcut: "",
                        icon: Some(Icon::FreeTransform),
                        enabled: has_doc,
                        active: active_transform_mode.unwrap_or(*last_transform_mode) == mode,
                        danger: false,
                    })
                }),
            );
            transform_entries
        } else if grp.id == "grp-shape" {
            shape_entries.extend(ShapeKind::ALL.iter().map(|&k| {
                PopupMenuEntry::Item(PopupMenuItem {
                    id: match k {
                        ShapeKind::Rect => "shape-rect",
                        ShapeKind::Ellipse => "shape-ellipse",
                        ShapeKind::Polygon => "shape-polygon",
                        ShapeKind::Star => "shape-star",
                        ShapeKind::Line => "shape-line",
                    },
                    label: k.label(),
                    shortcut: "",
                    icon: Some(shape_kind_icon(k)),
                    enabled: true,
                    active: shape_opts.kind == k,
                    danger: false,
                })
            }));
            shape_entries
        } else {
            grp.members
                .iter()
                .map(|&t| {
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: t.short_name(),
                        label: t.label(),
                        shortcut: "",
                        icon: Some(tool_icon(t)),
                        enabled: t.is_implemented_phase9(),
                        active: state.active_tool == t,
                        danger: false,
                    })
                })
                .collect()
        };
        let out = popup_menu_with_options(
            ctx,
            "editor_tool_flyout",
            pos,
            &entries,
            &mut is_open,
            PopupMenuOptions {
                trigger_rect: Some(trigger_rect),
                trailing_check: true,
                stay_open_ids: &[],
            },
        );
        if let Some(sel_name) = out.clicked_id.as_deref() {
            let transform_mode = match sel_name {
                "transform-free" => Some(TransformMode::Free),
                "transform-scale" => Some(TransformMode::Scale),
                "transform-rotate" => Some(TransformMode::Rotate),
                "transform-skew" => Some(TransformMode::Skew),
                "transform-distort" => Some(TransformMode::Distort),
                "transform-perspective" => Some(TransformMode::Perspective),
                "transform-warp" => Some(TransformMode::Warp),
                _ => None,
            };
            if let Some(mode) = transform_mode {
                *last_transform_mode = mode;
                intents.push(EditorUiIntent::BeginFreeTransform {
                    mode,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                });
                *open_flyout_group = None;
                return intents;
            }
            let shape_kind = match sel_name {
                "shape-rect" => Some(ShapeKind::Rect),
                "shape-ellipse" => Some(ShapeKind::Ellipse),
                "shape-polygon" => Some(ShapeKind::Polygon),
                "shape-star" => Some(ShapeKind::Star),
                "shape-line" => Some(ShapeKind::Line),
                _ => None,
            };
            if let Some(kind) = shape_kind {
                shape_opts.kind = kind;
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Shape,
                }));
            } else if let Some(&tool) = grp.members.iter().find(|t| t.short_name() == sel_name) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool,
                }));
            }
        }
        for (item_id, rect) in out.item_rects {
            push_semantic(
                semantics,
                format!("tool-flyout-{item_id}"),
                "button",
                item_id,
                rect,
                false,
            );
        }
        if !is_open {
            *open_flyout_group = None;
        }
    }

    if !ctx.input(|i| i.pointer.any_down()) {
        ctx.data_mut(|d| d.remove_temp::<bool>(hold_flag_id));
    }

    intents
}
