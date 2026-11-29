//! Bottom status bar with document metrics, cursor coordinates, and zoom controls.

use comp_egui_kit::{
    DesignTokens, Icon, active_palette, toolbar_icon_button, toolbar_separator_sized,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::EditorState;
use egui::{Align, Frame, Layout, Margin, Stroke, Ui};

use super::{EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};

pub fn render_status_bar(
    ui: &mut Ui,
    state: &EditorState,
    zoom: f32,
    cursor_doc_px: Option<(i32, i32)>,
    status_notice: Option<&str>,
    status_is_error: bool,
    semantics: &mut SemanticCollector,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ui.ctx());

    Frame::new()
        .fill(pal.bg_surface)
        .inner_margin(Margin::symmetric(10, 4))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.set_min_height(24.0);
            ui.horizontal(|ui| {
                if let Some(doc) = state.active_document() {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} × {} px  ·  {} layer{}  ·  {}",
                            doc.width,
                            doc.height,
                            doc.layers.len(),
                            if doc.layers.len() == 1 { "" } else { "s" },
                            state.active_tool.short_name()
                        ))
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("No document open")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }

                if let Some((cx, cy)) = cursor_doc_px {
                    toolbar_separator_sized(ui, 8.0, 12.0);
                    ui.label(
                        egui::RichText::new(format!("X: {cx}  Y: {cy}"))
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }

                if let Some(notice) = status_notice {
                    toolbar_separator_sized(ui, 8.0, 12.0);
                    ui.label(
                        egui::RichText::new(notice)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(if status_is_error {
                                pal.danger
                            } else {
                                pal.accent
                            }),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let r_actual = toolbar_icon_button(
                        ui,
                        Icon::ActualSize,
                        false,
                        true,
                        "Actual Size 1:1 (1)",
                        TOOLBAR_BTN_SIZE,
                    );
                    push_semantic(
                        semantics,
                        "status-zoom-100",
                        "button",
                        "Actual Size",
                        r_actual.rect,
                        false,
                    );
                    if r_actual.clicked() {
                        intents.push(EditorUiIntent::ZoomActualSize);
                    }

                    let r_fit = toolbar_icon_button(
                        ui,
                        Icon::FitView,
                        false,
                        true,
                        "Fit Canvas to View (0)",
                        TOOLBAR_BTN_SIZE,
                    );
                    push_semantic(
                        semantics,
                        "status-zoom-fit",
                        "button",
                        "Fit View",
                        r_fit.rect,
                        false,
                    );
                    if r_fit.clicked() {
                        intents.push(EditorUiIntent::ZoomFit);
                    }

                    let r_zi = toolbar_icon_button(
                        ui,
                        Icon::ZoomIn,
                        false,
                        true,
                        "Zoom In (+)",
                        TOOLBAR_BTN_SIZE,
                    );
                    if r_zi.clicked() {
                        intents.push(EditorUiIntent::ZoomIn);
                    }

                    ui.label(
                        egui::RichText::new(format!("{:.0}%", zoom * 100.0))
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_primary),
                    );

                    let r_zo = toolbar_icon_button(
                        ui,
                        Icon::ZoomOut,
                        false,
                        true,
                        "Zoom Out (-)",
                        TOOLBAR_BTN_SIZE,
                    );
                    if r_zo.clicked() {
                        intents.push(EditorUiIntent::ZoomOut);
                    }
                });
            });
        });

    intents
}
