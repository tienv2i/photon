//! Left Tool Rail with tool groups, flyouts, and Foreground/Background color controls.
//!
//! Unimplemented post-Phase 9 tools are explicitly disabled with clear tooltips —
//! no fake functionality is created.

use comp_egui_kit::{
    Icon, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, active_palette, paint_icon,
    popup_menu_with_options, toolbar_icon_button,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{EditorCommand, EditorState, EditorTool};
use egui::{Color32, Context, CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::{ColorPickerTarget, EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

#[derive(Debug, Clone, Copy)]
struct ToolGroup {
    id: &'static str,
    primary: EditorTool,
    members: &'static [EditorTool],
}

const TOOL_GROUPS: [ToolGroup; 7] = [
    ToolGroup {
        id: "grp-move",
        primary: EditorTool::Move,
        members: &[EditorTool::Move],
    },
    ToolGroup {
        id: "grp-nav",
        primary: EditorTool::Hand,
        members: &[EditorTool::Hand, EditorTool::Zoom],
    },
    ToolGroup {
        id: "grp-select",
        primary: EditorTool::SelectRect,
        members: &[EditorTool::SelectRect, EditorTool::Crop],
    },
    ToolGroup {
        id: "grp-paint",
        primary: EditorTool::Brush,
        members: &[EditorTool::Brush, EditorTool::Eraser, EditorTool::Gradient],
    },
    ToolGroup {
        id: "grp-sample",
        primary: EditorTool::Eyedropper,
        members: &[EditorTool::Eyedropper],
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
];

pub fn tool_icon(tool: EditorTool) -> Icon {
    match tool {
        EditorTool::Move => Icon::Move,
        EditorTool::Hand => Icon::Hand,
        EditorTool::Zoom => Icon::ZoomIn,
        EditorTool::SelectRect => Icon::SelectRect,
        EditorTool::Crop => Icon::Crop,
        EditorTool::Brush => Icon::Brush,
        EditorTool::Eraser => Icon::Eraser,
        EditorTool::Gradient => Icon::Gradient,
        EditorTool::Eyedropper => Icon::Eyedropper,
        EditorTool::Text => Icon::Text,
        EditorTool::Shape => Icon::Shape,
    }
}

pub fn render_tool_rail(
    ctx: &Context,
    ui: &mut Ui,
    state: &EditorState,
    open_flyout_group: &mut Option<&'static str>,
    flyout_anchor: &mut Option<(Pos2, Rect)>,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ctx);

    Frame::new()
        .fill(pal.bg_surface)
        .inner_margin(Margin::symmetric(5, 8))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.set_min_width(36.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;

                for grp in TOOL_GROUPS {
                    let active_in_group = grp
                        .members
                        .iter()
                        .copied()
                        .find(|&t| t == state.active_tool)
                        .unwrap_or(grp.primary);
                    let is_selected = grp.members.contains(&state.active_tool);
                    let any_implemented = grp.members.iter().any(|t| t.is_implemented_phase9());
                    let has_flyout = grp.members.len() > 1;

                    let tooltip = if has_flyout {
                        format!("{} (Right-click for group)", active_in_group.label())
                    } else {
                        active_in_group.label().to_owned()
                    };

                    let resp = toolbar_icon_button(
                        ui,
                        tool_icon(active_in_group),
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

                    if any_implemented && resp.clicked() && active_in_group.is_implemented_phase9()
                    {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                            tool: active_in_group,
                        }));
                    }
                    if has_flyout && resp.secondary_clicked() {
                        if *open_flyout_group == Some(grp.id) {
                            *open_flyout_group = None;
                        } else {
                            *open_flyout_group = Some(grp.id);
                            *flyout_anchor = Some((
                                Pos2::new(resp.rect.right() + 4.0, resp.rect.top()),
                                resp.rect,
                            ));
                        }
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
                    .on_hover_text("Foreground Color (Click to edit)")
                    .clicked()
                {
                    intents.push(EditorUiIntent::OpenColorPicker(
                        ColorPickerTarget::Foreground,
                    ));
                }
                let bg_resp = ui.interact(bg_rect, ui.scope_id().with("bg_swatch"), Sense::click());
                if bg_resp
                    .on_hover_text("Background Color (Click to edit)")
                    .clicked()
                {
                    intents.push(EditorUiIntent::OpenColorPicker(
                        ColorPickerTarget::Background,
                    ));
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
            });
        });

    if let Some(grp_id) = *open_flyout_group
        && let Some(grp) = TOOL_GROUPS.iter().find(|g| g.id == grp_id)
        && let Some((pos, trigger_rect)) = *flyout_anchor
    {
        let mut is_open = true;
        let entries: Vec<PopupMenuEntry<'_>> = grp
            .members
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
            .collect();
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
        if let Some(sel_name) = out.clicked_id.as_deref()
            && let Some(&tool) = grp.members.iter().find(|t| t.short_name() == sel_name)
        {
            intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                tool,
            }));
        }
        if !is_open {
            *open_flyout_group = None;
        }
    }

    intents
}
