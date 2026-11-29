//! App-local Viewer bottom status strip displaying playlist state and active DPI summary.

use comp_egui_kit::{ScaleState, active_palette};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Align, Frame, Id, Layout, Margin, Order, Rect, RichText, Stroke, Ui};
use viewer_protocol::{LoadStatus, ViewerState, ViewerViewMode};

fn display_status_path(raw: &str) -> std::borrow::Cow<'_, str> {
    if let Some(vr) = comp_open::VirtualEntryRef::parse_str(raw) {
        std::borrow::Cow::Owned(vr.display_status_label())
    } else {
        std::borrow::Cow::Borrowed(raw)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_status_bar(
    ui: &mut Ui,
    state: &ViewerState,
    scale: &ScaleState,
    effective_pixel_scale: f32,
    notice: Option<&str>,
    zone: Rect,
    visible: bool,
    semantics: &mut SemanticCollector,
) {
    if !visible {
        semantics.push(ViewportSemanticNode {
            id: "status-bar".to_owned(),
            role: "status".to_owned(),
            label: "Viewer Status".to_owned(),
            rect: Some(zone),
            enabled: true,
            selected: false,
            visible: false,
            value: Some("auto_hidden".to_owned()),
        });
        return;
    }

    let ctx = ui.ctx().clone();
    let pal = active_palette(&ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface.gamma_multiply(0.97))
        .inner_margin(Margin::symmetric(10, 3))
        .stroke(Stroke::new(1.0, pal.border));

    let area_resp = egui::Area::new(Id::unique("viewer_status"))
        .order(Order::Middle)
        .fixed_pos(zone.min)
        .constrain(false)
        .movable(false)
        .show(&ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_min_size(egui::vec2(
                    (zone.width() - 20.0).max(1.0),
                    (zone.height() - 6.0).max(1.0),
                ));
                ui.set_max_size(egui::vec2(
                    (zone.width() - 20.0).max(1.0),
                    (zone.height() - 6.0).max(1.0),
                ));
                let base_summary = match (&state.current_path, state.load_status, &state.image_info)
                {
                    (Some(path), LoadStatus::Ready, Some(info)) => {
                        let mode_suffix = match state.view_mode {
                            ViewerViewMode::Single => String::new(),
                            ViewerViewMode::Dual => {
                                if state.manga_rtl {
                                    " · Dual (RTL)".to_owned()
                                } else {
                                    " · Dual (LTR)".to_owned()
                                }
                            }
                            ViewerViewMode::Vertical => " · Manhwa".to_owned(),
                        };
                        let rot_suffix = if state.rotation_deg.rem_euclid(360) != 0 {
                            format!(" · {}°", state.rotation_deg.rem_euclid(360))
                        } else {
                            String::new()
                        };
                        let zoom_label = if state.view_mode == ViewerViewMode::Vertical {
                            format!("strip {:.0}%", state.zoom * 100.0)
                        } else if state.fit_to_window {
                            format!("fit {:.0}%", (effective_pixel_scale * 100.0).max(1.0))
                        } else {
                            format!("zoom {:.0}%", state.zoom * 100.0)
                        };
                        let path_disp = display_status_path(path);
                        format!(
                            "[{}/{}] {} - {}x{} ({}) - {zoom_label}{mode_suffix}{rot_suffix}",
                            state.current_index.unwrap_or(0) + 1,
                            state.playlist.len(),
                            path_disp,
                            info.width,
                            info.height,
                            info.format
                        )
                    }
                    (Some(path), LoadStatus::Loading, _) => {
                        format!("Loading {}...", display_status_path(path))
                    }
                    (Some(path), LoadStatus::Error, _) => format!(
                        "Error loading {}: {}",
                        display_status_path(path),
                        state
                            .last_error
                            .as_ref()
                            .map(|e| format!("{} ({})", e.message, e.code))
                            .unwrap_or_else(|| "unknown error".to_owned())
                    ),
                    _ => "Idle - click Open or use photon-image-viewerctl open <file>".to_owned(),
                };
                let summary = if let Some(msg) = notice {
                    format!("{msg}  |  {base_summary}")
                } else {
                    base_summary
                };
                let dpi_summary = format!(
                    "{} · ppp {:.2} (ui {:.0}% · font {:.0}%)",
                    scale.backend.as_str(),
                    scale.effective_pixels_per_point,
                    scale.user_ui_scale * 100.0,
                    scale.effective_font_scale * 100.0
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let badge = ui.label(RichText::new(&dpi_summary).small().color(pal.text_muted));
                    semantics.record_response(
                        "dpi-badge",
                        "status",
                        "DPI Scale Summary",
                        &badge,
                        false,
                        Some(dpi_summary),
                    );
                    ui.add_space(10.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let lbl = ui.add(
                            egui::Label::new(
                                RichText::new(&summary).small().color(pal.text_secondary),
                            )
                            .truncate(),
                        );
                        semantics.record_response(
                            "status-bar",
                            "status",
                            "Viewer Status",
                            &lbl,
                            false,
                            Some(summary),
                        );
                    });
                });
            });
        });
    if ui.is_enabled() {
        ctx.move_to_top(area_resp.response.layer_id);
    }
}
