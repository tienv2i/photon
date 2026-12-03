//! Multi-document tab bar for the Editor. Context-sensitive Tool Options now lives in the
//! right sidebar (tabbed together with History) — see `components/right_panels.rs`.

use comp_egui_kit::{
    DesignTokens, Icon, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, active_palette,
    paint_icon, popup_menu_with_options, toolbar_icon_button,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{DocumentId, EditorCommand, EditorState};
use egui::{CornerRadius, Frame, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::{EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

#[derive(Debug, Clone, Default)]
pub struct DocTabsMenuState {
    pub open: bool,
    pub doc_id: Option<DocumentId>,
    pub anchor: Pos2,
}

pub fn render_doc_tabs(
    ui: &mut Ui,
    state: &EditorState,
    tab_menu: &mut DocTabsMenuState,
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
                                if lbl.middle_clicked() {
                                    intents.push(EditorUiIntent::RequestCloseDocument {
                                        doc_id: doc.id,
                                    });
                                }
                                if lbl.secondary_clicked() {
                                    tab_menu.open = true;
                                    tab_menu.doc_id = Some(doc.id);
                                    tab_menu.anchor = lbl
                                        .interact_pointer_pos()
                                        .or_else(|| ui.input(|i| i.pointer.hover_pos()))
                                        .unwrap_or_else(|| lbl.rect.left_bottom());
                                }
                                let (close_rect, close_resp) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                                let close_col = if close_resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                };
                                paint_icon(ui.painter(), close_rect, Icon::Close, close_col);
                                if close_resp
                                    .on_hover_text("Close document (Ctrl+W)")
                                    .clicked()
                                {
                                    intents.push(EditorUiIntent::RequestCloseDocument {
                                        doc_id: doc.id,
                                    });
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

    if tab_menu.open
        && let Some(target_id) = tab_menu.doc_id
        && let Some(doc) = state.documents.iter().find(|d| d.id == target_id)
    {
        let has_path = doc.save_path.as_deref().or(doc.path.as_deref()).is_some();
        let has_others = state.documents.len() > 1;
        let entries = vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-dup",
                label: "Duplicate Image",
                shortcut: "",
                icon: Some(Icon::Duplicate),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-save",
                label: "Save",
                shortcut: "Ctrl+S",
                icon: Some(Icon::Save),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-save-as",
                label: "Save As…",
                shortcut: "Ctrl+Shift+S",
                icon: Some(Icon::Save),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-export",
                label: "Export…",
                shortcut: "Ctrl+Shift+E",
                icon: Some(Icon::Export),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-open-viewer",
                label: "Open in Image Viewer",
                shortcut: "",
                icon: Some(Icon::Viewer),
                enabled: has_path,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-reveal-manager",
                label: "Reveal in File Manager",
                shortcut: "",
                icon: Some(Icon::FolderOpen),
                enabled: has_path,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-close",
                label: "Close",
                shortcut: "Ctrl+W",
                icon: Some(Icon::Close),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-close-others",
                label: "Close Others",
                shortcut: "",
                icon: Some(Icon::Close),
                enabled: has_others,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tab-close-all",
                label: "Close All",
                shortcut: "Ctrl+Alt+W",
                icon: Some(Icon::Close),
                enabled: true,
                active: false,
                danger: true,
            }),
        ];
        let out = popup_menu_with_options(
            ui.ctx(),
            "editor_doc_tab_context_menu",
            tab_menu.anchor,
            &entries,
            &mut tab_menu.open,
            PopupMenuOptions {
                trigger_rect: None,
                trailing_check: false,
                stay_open_ids: &[],
            },
        );
        if let Some(id) = out.clicked_id.as_deref() {
            match id {
                "tab-dup" => {
                    intents.push(EditorUiIntent::DuplicateDocumentRequested {
                        doc_id: Some(target_id),
                    });
                }
                "tab-save" => {
                    if state.active_doc_id != Some(target_id) {
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                            doc_id: target_id,
                        }));
                    }
                    intents.push(EditorUiIntent::SaveDialog);
                }
                "tab-save-as" => {
                    if state.active_doc_id != Some(target_id) {
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                            doc_id: target_id,
                        }));
                    }
                    intents.push(EditorUiIntent::SaveAsDialog);
                }
                "tab-export" => {
                    if state.active_doc_id != Some(target_id) {
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                            doc_id: target_id,
                        }));
                    }
                    intents.push(EditorUiIntent::ExportDialog);
                }
                "tab-open-viewer" => {
                    if state.active_doc_id != Some(target_id) {
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                            doc_id: target_id,
                        }));
                    }
                    intents.push(EditorUiIntent::OpenInViewerRequested);
                }
                "tab-reveal-manager" => {
                    if state.active_doc_id != Some(target_id) {
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                            doc_id: target_id,
                        }));
                    }
                    intents.push(EditorUiIntent::RevealInManagerRequested);
                }
                "tab-close" => {
                    intents.push(EditorUiIntent::RequestCloseDocument { doc_id: target_id });
                }
                "tab-close-others" => {
                    intents.push(EditorUiIntent::RequestCloseOtherDocuments {
                        keep_doc_id: target_id,
                    });
                }
                "tab-close-all" => {
                    intents.push(EditorUiIntent::RequestCloseAllDocuments);
                }
                _ => {}
            }
        }
    } else if tab_menu.open {
        tab_menu.open = false;
    }

    intents
}
