//! Multi-document tab bar for the Editor. Context-sensitive Tool Options now lives in the
//! right sidebar (tabbed together with History) — see `components/right_panels.rs`.

use comp_egui_kit::{DesignTokens, Icon, active_palette, paint_icon, toolbar_icon_button};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{EditorCommand, EditorState};
use egui::{CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::{EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

pub fn render_doc_tabs(
    ui: &mut Ui,
    state: &EditorState,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ui.ctx());
    let mut active_tab_rect: Option<Rect> = None;
    let mut inactive_tabs: Vec<Rect> = Vec::new();

    let strip_resp = Frame::NONE
        .fill(pal.bg_elevated)
        .inner_margin(Margin {
            left: 8,
            right: 8,
            top: 4,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(28.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for doc in &state.documents {
                    let is_active = state.active_doc_id == Some(doc.id);
                    let title = if doc.dirty {
                        format!("{} *", doc.title)
                    } else {
                        doc.title.clone()
                    };
                    let fill = if is_active {
                        pal.bg_surface
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let tab_out = Frame::NONE
                        .fill(fill)
                        .corner_radius(CornerRadius {
                            nw: 4,
                            ne: 4,
                            sw: 0,
                            se: 0,
                        })
                        .inner_margin(Margin {
                            left: 10,
                            right: 8,
                            top: 5,
                            bottom: 5,
                        })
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
                        });
                    let rect = tab_out.response.rect;
                    if is_active {
                        active_tab_rect = Some(rect);
                    } else {
                        inactive_tabs.push(rect);
                    }
                    push_semantic(
                        semantics,
                        format!("doc-tab-{}", doc.id.0),
                        "tab",
                        title,
                        rect,
                        is_active,
                    );
                }

                ui.add_space(4.0);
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
        })
        .response;

    let r = strip_resp.rect;
    let bot_y = r.bottom() - 0.5;
    let border_stroke = Stroke::new(1.0, pal.border);
    for tr in inactive_tabs {
        ui.painter().vline(
            tr.right() - 0.5,
            (tr.top() + 5.0)..=(tr.bottom() - 5.0),
            border_stroke,
        );
    }
    if let Some(ar) = active_tab_rect {
        if ar.left() > r.left() {
            ui.painter()
                .hline(r.left()..=ar.left(), bot_y, border_stroke);
        }
        if ar.right() < r.right() {
            ui.painter()
                .hline(ar.right()..=r.right(), bot_y, border_stroke);
        }
        let tab_stroke = Stroke::new(1.0, pal.border_strong);
        ui.painter()
            .vline(ar.left() + 0.5, ar.top()..=r.bottom(), tab_stroke);
        ui.painter()
            .vline(ar.right() - 0.5, ar.top()..=r.bottom(), tab_stroke);
        ui.painter().rect_filled(
            Rect::from_min_max(
                Pos2::new(ar.left(), ar.top()),
                Pos2::new(ar.right(), ar.top() + 2.0),
            ),
            CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            pal.accent,
        );
    } else {
        ui.painter().hline(r.x_range(), bot_y, border_stroke);
    }

    intents
}
