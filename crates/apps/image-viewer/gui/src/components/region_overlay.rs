//! Region OCR / Translate canvas overlay: selection rectangle, handles, OCR boxes and a
//! progress badge. Pure painting; nothing is baked into the page texture.

use egui::{Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind};

use viewer_protocol::{RegionJobStatus, RegionToolState, ViewerState};

use super::region_mapper::{RegionMapper, SourceRegion};

/// Selection accent (kept distinct from the palette's text/border colors).
const SELECTION_STROKE: Color32 = Color32::from_rgb(64, 156, 255);
const OCR_BOX_STROKE: Color32 = Color32::from_rgb(255, 186, 66);
const TRANSLATION_FILL: Color32 = Color32::from_rgba_premultiplied(20, 20, 24, 210);
const TRANSLATION_STROKE: Color32 = Color32::from_rgb(120, 230, 160);

/// One result box already projected into canvas space.
#[derive(Debug, Clone)]
pub struct OverlayBox {
    pub rect: Rect,
    pub text: String,
    pub confidence: f32,
}

/// Canvas-space boxes ready for painting.
#[derive(Debug, Default, Clone)]
pub struct OverlayLayout {
    pub selection: Option<Rect>,
    pub ocr: Vec<OverlayBox>,
    pub translations: Vec<OverlayBox>,
    pub badge: Option<String>,
}

/// Build overlay boxes from state. Returns `None` when the tool is inactive *and* there is no
/// committed result, so an idle canvas pays nothing.
pub fn layout_overlay(state: &ViewerState, mapper: Option<&RegionMapper>) -> Option<OverlayLayout> {
    let capturing = state.region_tool.is_capturing();
    let dragging = match &state.region_tool {
        RegionToolState::Dragging {
            start_x,
            start_y,
            current_x,
            current_y,
            ..
        } => Some(Rect::from_two_pos(
            Pos2::new(*start_x, *start_y),
            Pos2::new(*current_x, *current_y),
        )),
        _ => None,
    };
    if !capturing
        && dragging.is_none()
        && state.region_result.is_none()
        && state.region_job.is_none()
    {
        return None;
    }
    let mut layout = OverlayLayout {
        selection: dragging,
        ..OverlayLayout::default()
    };
    if let Some(mapper) = mapper
        && let Some(result) = &state.region_result
    {
        if state.region_show_ocr {
            layout.ocr = result
                .ocr_blocks
                .iter()
                .map(|block| OverlayBox {
                    rect: mapper.source_rect_to_canvas(SourceRegion {
                        x: block.x,
                        y: block.y,
                        width: block.width,
                        height: block.height,
                    }),
                    text: block.text.clone(),
                    confidence: block.confidence,
                })
                .collect();
        }
        if state.region_show_translation {
            layout.translations = result
                .translations
                .iter()
                .filter_map(|seg| {
                    let block = result.ocr_blocks.get(seg.block_index)?;
                    Some(OverlayBox {
                        rect: mapper.source_rect_to_canvas(SourceRegion {
                            x: block.x,
                            y: block.y,
                            width: block.width,
                            height: block.height,
                        }),
                        text: seg.translated_text.clone(),
                        confidence: block.confidence,
                    })
                })
                .collect();
        }
    }
    layout.badge = match &state.region_job {
        Some(RegionJobStatus::Running { stage, percent, .. }) => {
            let pct = percent.unwrap_or(0.0).clamp(0.0, 100.0);
            Some(format!("{stage} {pct:.0}%"))
        }
        Some(RegionJobStatus::Queued) => Some("queued".to_owned()),
        Some(RegionJobStatus::Failed { .. }) => Some("failed".to_owned()),
        _ => None,
    };
    Some(layout)
}

/// Paint the overlay layers (selection → OCR → translation → badge).
pub fn paint_overlay(painter: &Painter, layout: &OverlayLayout, ppp: f32) {
    let hair = (1.0 * ppp).max(1.0);
    if let Some(sel) = layout.selection {
        painter.rect_filled(sel, 2.0, Color32::from_rgba_premultiplied(64, 156, 255, 28));
        painter.rect_stroke(
            sel,
            2.0,
            Stroke::new(hair * 1.5, SELECTION_STROKE),
            StrokeKind::Inside,
        );
        let handle = 4.0 * ppp;
        for corner in [
            sel.left_top(),
            sel.right_top(),
            sel.left_bottom(),
            sel.right_bottom(),
        ] {
            painter.rect_filled(
                Rect::from_center_size(corner, egui::Vec2::splat(handle)),
                1.0,
                SELECTION_STROKE,
            );
        }
    }

    let ocr_font = FontId::proportional(11.0 * ppp);
    for (idx, box_) in layout.ocr.iter().enumerate() {
        painter.rect_stroke(
            box_.rect,
            2.0,
            Stroke::new(hair, OCR_BOX_STROKE),
            StrokeKind::Inside,
        );
        let label = if box_.confidence > 0.0 {
            format!(
                "{}. {} ({:.0}%)",
                idx + 1,
                box_.text,
                box_.confidence * 100.0
            )
        } else {
            format!("{}. {}", idx + 1, box_.text)
        };
        paint_box_label(painter, box_.rect, &label, ocr_font.clone(), OCR_BOX_STROKE);
    }

    for box_ in &layout.translations {
        painter.rect_filled(box_.rect, 2.0, TRANSLATION_FILL);
        painter.rect_stroke(
            box_.rect,
            2.0,
            Stroke::new(hair, TRANSLATION_STROKE),
            StrokeKind::Inside,
        );
        paint_box_label(
            painter,
            box_.rect,
            &box_.text,
            ocr_font.clone(),
            Color32::WHITE,
        );
    }

    if let Some(badge) = &layout.badge
        && let Some(anchor) = layout
            .selection
            .map(|r| r.right_top())
            .or_else(|| layout.ocr.first().map(|b| b.rect.right_top()))
    {
        let pos = anchor + egui::vec2(6.0 * ppp, -6.0 * ppp);
        let galley = painter.layout_no_wrap(badge.clone(), ocr_font.clone(), Color32::WHITE);
        let bg = Rect::from_min_size(
            pos - egui::vec2(4.0, 2.0) * ppp,
            galley.size() + egui::vec2(8.0, 4.0) * ppp,
        );
        painter.rect_filled(bg, 3.0, Color32::from_rgba_premultiplied(24, 24, 28, 230));
        painter.galley(pos, galley, Color32::WHITE);
    }
}

fn paint_box_label(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    let avail = rect.width().max(24.0);
    let galley = painter.layout(text.to_owned(), font, color, avail);
    let at = rect.left_top() + egui::vec2(2.0, 2.0);
    let bg = Rect::from_min_size(at, galley.size()).expand2(egui::vec2(2.0, 1.0));
    painter.rect_filled(bg, 2.0, Color32::from_rgba_premultiplied(16, 16, 18, 170));
    painter.galley(at, galley, color);
}

/// Helper for hit-testing an OCR box (click → focus result item in the sidebar).
pub fn hit_test(layout: &OverlayLayout, pos: Pos2) -> Option<usize> {
    layout.ocr.iter().position(|b| b.rect.contains(pos))
}
