//! Multi-document tab bar for the Editor. Context-sensitive Tool Options now lives in the
//! right sidebar (tabbed together with History) — see `components/right_panels.rs`.

use comp_egui_kit::{DesignTokens, Icon, active_palette, paint_icon, toolbar_icon_button};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{EditorCommand, EditorState};
use egui::{CornerRadius, Frame, Margin, Sense, Stroke, Ui, Vec2};

use super::{EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

pub fn render_doc_tabs(
    ui: &mut Ui,
    state: &EditorState,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ui.ctx());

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

    intents
}
