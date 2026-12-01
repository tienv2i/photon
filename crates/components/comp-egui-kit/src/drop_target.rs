//! Shared drag-and-drop file/folder receiver and translucent Studio drop-zone overlay
//! working directly on `&egui::Context` and `&egui::Ui` (`L2`).

use std::path::PathBuf;

use egui::{Align2, Color32, Context, CornerRadius, FontId, Rect, Stroke, StrokeKind, Ui};

use crate::theme::active_palette;

#[derive(Debug, Clone, Default)]
pub struct FileDropPoll {
    pub hovering_count: usize,
    pub dropped_paths: Vec<PathBuf>,
}

/// Poll `egui` raw input for hovered or newly-dropped files/folders from the OS desktop.
pub fn poll_file_drop(ctx: &Context) -> FileDropPoll {
    ctx.input(|input| {
        let hovering_count = input.raw.hovered_files.len();
        let mut dropped_paths = Vec::new();
        for df in &input.raw.dropped_files {
            let p = df.path();
            if !p.as_os_str().is_empty() {
                dropped_paths.push(p.to_path_buf());
            }
        }
        FileDropPoll {
            hovering_count,
            dropped_paths,
        }
    })
}

/// Paint a crisp Studio drop-zone highlight over `rect` while the user drags files over the window.
pub fn paint_drop_overlay(ui: &Ui, rect: Rect, message: &str) {
    let pal = active_palette(ui.ctx());
    let inset = rect.shrink(12.0);
    let painter = ui.painter();
    painter.rect_filled(
        inset,
        CornerRadius::same(10),
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 36),
    );
    painter.rect_stroke(
        inset,
        CornerRadius::same(10),
        Stroke::new(2.0, pal.accent),
        StrokeKind::Inside,
    );
    painter.text(
        inset.center(),
        Align2::CENTER_CENTER,
        message,
        FontId::proportional(16.0),
        pal.text_primary,
    );
}
