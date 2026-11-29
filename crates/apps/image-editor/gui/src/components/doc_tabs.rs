//! Multi-document tab bar and context-sensitive Tool Options bar.

use comp_egui_kit::{
    DesignTokens, Icon, active_palette, paint_icon, toolbar_icon_button, toolbar_separator_sized,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{EditorCommand, EditorState, EditorTool};
use egui::{Align, CornerRadius, Frame, Layout, Margin, Sense, Stroke, Ui, Vec2};

use super::{EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

pub fn render_doc_tabs_and_tool_options(
    ui: &mut Ui,
    state: &EditorState,
    zoom: f32,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ui.ctx());

    // Row 1: Multi-document tab bar
    Frame::new()
        .fill(pal.bg_surface)
        .inner_margin(Margin::symmetric(8, 3))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(26.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for doc in &state.documents {
                    let is_active = state.active_doc_id == Some(doc.id);
                    let title = if doc.dirty {
                        format!("{} *", doc.title)
                    } else {
                        doc.title.clone()
                    };
                    let fill = if is_active {
                        pal.bg_elevated
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let stroke = if is_active {
                        Stroke::new(1.0, pal.border_strong)
                    } else {
                        Stroke::new(1.0, pal.border)
                    };
                    let tab_resp = Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let lbl = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&title)
                                            .size(DesignTokens::TEXT_CONTROL)
                                            .color(if is_active {
                                                pal.text_primary
                                            } else {
                                                pal.text_secondary
                                            }),
                                    )
                                    .sense(Sense::click()),
                                );
                                if lbl.clicked() && !is_active {
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::SelectDocument { doc_id: doc.id },
                                    ));
                                }
                                let (close_rect, close_resp) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                                let close_col = if close_resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                };
                                paint_icon(ui.painter(), close_rect, Icon::Close, close_col);
                                if close_resp.on_hover_text("Close document").clicked() {
                                    intents.push(EditorUiIntent::Command(
                                        EditorCommand::CloseDocument { doc_id: doc.id },
                                    ));
                                }
                            });
                        })
                        .response;
                    push_semantic(
                        semantics,
                        format!("doc-tab-{}", doc.id.0),
                        "tab",
                        title,
                        tab_resp.rect,
                        is_active,
                    );
                }

                let add_resp = toolbar_icon_button(
                    ui,
                    Icon::Plus,
                    false,
                    true,
                    "New Document (Ctrl+N)",
                    TOOLBAR_BTN_SIZE,
                );
                push_semantic(
                    semantics,
                    "btn-tab-new-doc",
                    "button",
                    "New Document",
                    add_resp.rect,
                    false,
                );
                if add_resp.clicked() {
                    intents.push(EditorUiIntent::OpenNewDocModal);
                }
            });
        });

    // Row 2: Context-sensitive Tool Options bar
    Frame::new()
        .fill(pal.bg_app)
        .inner_margin(Margin::symmetric(10, 4))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(26.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    egui::RichText::new(format!("Tool: {}", state.active_tool.short_name()))
                        .strong()
                        .size(DesignTokens::TEXT_CONTROL)
                        .color(pal.text_primary),
                );
                toolbar_separator_sized(ui, 6.0, 14.0);

                match state.active_tool {
                    EditorTool::Move => {
                        if let Some(doc) = state.active_document()
                            && let Some(active_id) = doc.active_layer_id
                            && let Some(layer) = doc.layers.iter().find(|l| l.id == active_id)
                        {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Layer: {}   Offset: ({}, {}) px",
                                    layer.name, layer.offset_x, layer.offset_y
                                ))
                                .size(DesignTokens::TEXT_CONTROL)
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
                                    .size(DesignTokens::TEXT_CONTROL)
                                    .color(pal.text_muted),
                            );
                        }
                    }
                    EditorTool::Hand => {
                        ui.label(
                            egui::RichText::new("Drag canvas to pan · Spacebar temporary hand")
                                .size(DesignTokens::TEXT_CONTROL)
                                .color(pal.text_secondary),
                        );
                        if ui.button("Fit").clicked() {
                            intents.push(EditorUiIntent::ZoomFit);
                        }
                        if ui.button("100%").clicked() {
                            intents.push(EditorUiIntent::ZoomActualSize);
                        }
                    }
                    EditorTool::Zoom => {
                        ui.label(
                            egui::RichText::new(format!("Scale: {:.0}%", zoom * 100.0))
                                .size(DesignTokens::TEXT_CONTROL)
                                .color(pal.text_secondary),
                        );
                        if ui.button("-").clicked() {
                            intents.push(EditorUiIntent::ZoomOut);
                        }
                        if ui.button("+").clicked() {
                            intents.push(EditorUiIntent::ZoomIn);
                        }
                        if ui.button("Fit").clicked() {
                            intents.push(EditorUiIntent::ZoomFit);
                        }
                        if ui.button("100%").clicked() {
                            intents.push(EditorUiIntent::ZoomActualSize);
                        }
                    }
                    other => {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} is disabled (deferred to post-Phase 9)",
                                other.short_name()
                            ))
                            .size(DesignTokens::TEXT_CONTROL)
                            .color(pal.text_muted),
                        );
                    }
                }
            });
        });

    intents
}
