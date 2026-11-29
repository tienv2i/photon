//! App-local bottom status strip for `photon-image-manager`.

use comp_dir_scan::browser::format_bytes;
use comp_egui_kit::{ScaleState, active_palette, truncated_label};
use comp_egui_viewport::SemanticCollector;
use egui::{Align, Frame, Layout, Margin, Stroke, Ui};
use manager_protocol::{ManagerState, ThumbDiagnostics};

pub fn render_status_bar(
    ui: &mut Ui,
    state: &ManagerState,
    shown_count: usize,
    thumb_diag: &ThumbDiagnostics,
    scale: &ScaleState,
    notice: Option<&str>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::symmetric(10, 4))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            let folder_count = state.entries.iter().filter(|e| e.is_dir).count();
            let image_count = state.entries.iter().filter(|e| e.is_image).count();
            let sel_count = state.selection.len();
            let sel_bytes: u64 = state
                .entries
                .iter()
                .filter(|e| state.selection.contains(&e.path) && !e.is_dir)
                .map(|e| e.size)
                .sum();

            let base_summary = if let Some(msg) = notice {
                msg.to_owned()
            } else if sel_count > 0 {
                format!(
                    "{shown_count} shown ({image_count} images, {folder_count} folders) · {sel_count} selected ({})",
                    format_bytes(sel_bytes)
                )
            } else {
                format!(
                    "{shown_count} items ({image_count} images, {folder_count} folders) · cache {} RAM / {} GPU",
                    format_bytes(thumb_diag.ram_cache_bytes as u64),
                    format_bytes(thumb_diag.gpu_cache_bytes as u64)
                )
            };

            let dpi_summary = format!(
                "{} · ppp {:.2} (ui {:.0}% · font {:.0}%)",
                scale.backend.as_str(),
                scale.effective_pixels_per_point,
                scale.user_ui_scale * 100.0,
                scale.effective_font_scale * 100.0
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let badge = ui.label(egui::RichText::new(&dpi_summary).small().color(pal.text_muted));
                semantics.record_response(
                    "dpi-badge",
                    "status",
                    "DPI Scale Summary",
                    &badge,
                    false,
                    Some(dpi_summary),
                );
                let avail_left = (ui.available_width() - 12.0).max(40.0);
                let lbl = truncated_label(ui, &base_summary, avail_left);
                semantics.record_response(
                    "status-summary",
                    "status",
                    "Manager Status",
                    &lbl,
                    false,
                    Some(base_summary),
                );
            });
        });
}
