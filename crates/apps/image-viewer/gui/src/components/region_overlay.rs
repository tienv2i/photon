//! Region OCR / Translate canvas overlay: selection rectangle, handles, OCR boxes and a
//! progress badge. Pure painting; nothing is baked into the page texture.

use std::collections::HashMap;

use egui::{Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind};

use viewer_protocol::{RegionJobStatus, RegionToolState, ViewerState};

use super::region_mapper::{RegionMapper, SourceRegion};

/// Selection accent (kept distinct from the palette's text/border colors).
const SELECTION_STROKE: Color32 = Color32::from_rgb(64, 156, 255);
/// High-opacity covering mask for OCR text boxes so original underlying glyphs stay hidden.
const OCR_MASK_FILL: Color32 = Color32::from_rgba_premultiplied(20, 22, 28, 244);
const OCR_BOX_STROKE: Color32 = Color32::from_rgb(255, 186, 66);
/// High-opacity covering mask for translated text boxes.
const TRANSLATION_MASK_FILL: Color32 = Color32::from_rgba_premultiplied(18, 26, 22, 246);
const TRANSLATION_STROKE: Color32 = Color32::from_rgb(120, 230, 160);
const MASK_TEXT_COLOR: Color32 = Color32::from_rgb(245, 246, 248);

/// One region frame box already projected into canvas space.
#[derive(Debug, Clone)]
pub struct OverlayRegionFrame {
    pub region_id: String,
    pub index_one_based: usize,
    pub rect: Rect,
    pub selected: bool,
}

/// One result box already projected into canvas space.
#[derive(Debug, Clone)]
pub struct OverlayBox {
    pub region_id: String,
    pub rect: Rect,
    pub text: String,
}

/// Canvas-space boxes ready for painting.
#[derive(Debug, Default, Clone)]
pub struct OverlayLayout {
    pub selection: Option<Rect>,
    pub frames: Vec<OverlayRegionFrame>,
    pub ocr: Vec<OverlayBox>,
    pub translations: Vec<OverlayBox>,
    pub badge: Option<String>,
}

fn push_result_boxes(
    layout: &mut OverlayLayout,
    mapper: &RegionMapper,
    state: &ViewerState,
    result: &viewer_protocol::ViewerRegionResult,
) {
    let mut translations_by_block: HashMap<usize, &str> = HashMap::new();
    if state.region_show_translation {
        for seg in &result.translations {
            translations_by_block
                .entry(seg.block_index)
                .or_insert(seg.translated_text.as_str());
        }
    }
    for (idx, block) in result.ocr_blocks.iter().enumerate() {
        let rect = mapper.source_rect_to_canvas(SourceRegion {
            x: block.x,
            y: block.y,
            width: block.width,
            height: block.height,
        });
        if let Some(translated_text) = translations_by_block.get(&idx) {
            layout.translations.push(OverlayBox {
                region_id: result.region_id.clone(),
                rect,
                text: (*translated_text).to_owned(),
            });
        } else if state.region_show_ocr {
            layout.ocr.push(OverlayBox {
                region_id: result.region_id.clone(),
                rect,
                text: block.text.clone(),
            });
        }
    }
}

/// Build overlay boxes from state. Returns `None` when the tool is inactive *and* there is no
/// committed result or visible region entry, so an idle canvas pays nothing.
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
        && state.region_entries.is_empty()
        && state.region_job.is_none()
    {
        return None;
    }
    let mut layout = OverlayLayout {
        selection: dragging,
        ..OverlayLayout::default()
    };
    let show_global_overlay = state.region_show_ocr || state.region_show_translation;
    if let Some(mapper) = mapper {
        if !state.region_entries.is_empty() {
            if show_global_overlay {
                for (idx, entry) in state.region_entries.iter().enumerate() {
                    if !entry.visible {
                        continue;
                    }
                    let frame_rect = mapper.source_rect_to_canvas(SourceRegion {
                        x: entry.x,
                        y: entry.y,
                        width: entry.width,
                        height: entry.height,
                    });
                    let selected =
                        state.selected_region_id.as_deref() == Some(entry.region_id.as_str());
                    layout.frames.push(OverlayRegionFrame {
                        region_id: entry.region_id.clone(),
                        index_one_based: idx + 1,
                        rect: frame_rect,
                        selected,
                    });
                    push_result_boxes(&mut layout, mapper, state, &entry.result);
                }
            }
        } else if show_global_overlay && let Some(result) = &state.region_result {
            push_result_boxes(&mut layout, mapper, state, result);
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

/// Paint the overlay layers (selection → covering OCR / translation masks → badge).
pub fn paint_overlay(painter: &Painter, layout: &OverlayLayout, ppp: f32, fit_text_to_box: bool) {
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

    for frame in &layout.frames {
        let stroke = if frame.selected {
            Stroke::new(hair * 1.75, SELECTION_STROKE)
        } else {
            Stroke::new(hair, Color32::from_rgba_premultiplied(150, 175, 200, 180))
        };
        painter.rect_stroke(frame.rect, 3.0, stroke, StrokeKind::Inside);
        let tag = format!("#{}", frame.index_one_based);
        let tag_font = FontId::proportional(10.0 * ppp);
        let galley = painter.layout_no_wrap(tag, tag_font, Color32::WHITE);
        let tag_bg = Rect::from_min_size(
            frame.rect.left_top(),
            galley.size() + egui::vec2(6.0, 2.0) * ppp,
        );
        let bg_col = if frame.selected {
            SELECTION_STROKE
        } else {
            Color32::from_rgba_premultiplied(36, 40, 48, 220)
        };
        painter.rect_filled(tag_bg, 2.0, bg_col);
        painter.galley(
            tag_bg.min + egui::vec2(3.0, 1.0) * ppp,
            galley,
            Color32::WHITE,
        );
    }

    for box_ in &layout.ocr {
        paint_covering_mask_box(
            painter,
            box_.rect,
            &box_.text,
            OCR_MASK_FILL,
            OCR_BOX_STROKE,
            hair,
            ppp,
            fit_text_to_box,
        );
    }

    for box_ in &layout.translations {
        paint_covering_mask_box(
            painter,
            box_.rect,
            &box_.text,
            TRANSLATION_MASK_FILL,
            TRANSLATION_STROKE,
            hair,
            ppp,
            fit_text_to_box,
        );
    }

    let badge_font = FontId::proportional(11.0 * ppp);
    if let Some(badge) = &layout.badge
        && let Some(anchor) = layout
            .selection
            .map(|r| r.right_top())
            .or_else(|| layout.translations.first().map(|b| b.rect.right_top()))
            .or_else(|| layout.ocr.first().map(|b| b.rect.right_top()))
    {
        let pos = anchor + egui::vec2(6.0 * ppp, -6.0 * ppp);
        let galley = painter.layout_no_wrap(badge.clone(), badge_font, Color32::WHITE);
        let bg = Rect::from_min_size(
            pos - egui::vec2(4.0, 2.0) * ppp,
            galley.size() + egui::vec2(8.0, 4.0) * ppp,
        );
        painter.rect_filled(bg, 3.0, Color32::from_rgba_premultiplied(24, 24, 28, 230));
        painter.galley(pos, galley, Color32::WHITE);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_covering_mask_box(
    painter: &Painter,
    rect: Rect,
    text: &str,
    fill: Color32,
    stroke_color: Color32,
    hair: f32,
    ppp: f32,
    fit_text_to_box: bool,
) {
    painter.rect_filled(rect, 3.0, fill);
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(hair, stroke_color),
        StrokeKind::Inside,
    );
    let pad = (4.0 * ppp).min((rect.width().min(rect.height()) * 0.2).max(1.0));
    let inner = rect.shrink(pad);
    if inner.width() <= 2.0 || inner.height() <= 2.0 || text.trim().is_empty() {
        return;
    }
    let font = fit_mask_font(painter, text, inner, ppp, fit_text_to_box);
    let galley = painter.layout(text.to_owned(), font, MASK_TEXT_COLOR, inner.width());
    let clipped = painter.with_clip_rect(inner);
    let dy = ((inner.height() - galley.size().y) * 0.5).max(0.0);
    clipped.galley(
        inner.left_top() + egui::vec2(0.0, dy),
        galley,
        MASK_TEXT_COLOR,
    );
}

fn fit_mask_font(
    painter: &Painter,
    text: &str,
    inner: Rect,
    ppp: f32,
    fit_text_to_box: bool,
) -> FontId {
    let base_size = 12.0 * ppp;
    if !fit_text_to_box {
        return FontId::proportional(base_size);
    }
    let min_size = 8.0 * ppp;
    let max_size = (inner.height() * 0.65).clamp(min_size, 18.0 * ppp);
    let mut size = max_size;
    while size > min_size + 0.5 {
        let galley = painter.layout(
            text.to_owned(),
            FontId::proportional(size),
            MASK_TEXT_COLOR,
            inner.width(),
        );
        if galley.size().y <= inner.height() + 0.5 && galley.size().x <= inner.width() + 0.5 {
            return FontId::proportional(size);
        }
        size = (size - 1.0 * ppp).max(min_size);
    }
    FontId::proportional(min_size)
}

/// Helper for hit-testing an OCR or translation overlay box (click → focus result item in the sidebar).
#[cfg(test)]
pub fn hit_test(layout: &OverlayLayout, pos: Pos2) -> Option<usize> {
    layout
        .translations
        .iter()
        .position(|b| b.rect.contains(pos))
        .or_else(|| layout.ocr.iter().position(|b| b.rect.contains(pos)))
}

/// Hit-test a visible overlay region (`frames` / `translations` / `ocr`) and return its `region_id`.
pub fn hit_test_region_id(layout: &OverlayLayout, pos: Pos2) -> Option<&str> {
    layout
        .translations
        .iter()
        .rev()
        .find(|b| b.rect.contains(pos))
        .map(|b| b.region_id.as_str())
        .or_else(|| {
            layout
                .ocr
                .iter()
                .rev()
                .find(|b| b.rect.contains(pos))
                .map(|b| b.region_id.as_str())
        })
        .or_else(|| {
            layout
                .frames
                .iter()
                .rev()
                .find(|f| f.rect.contains(pos))
                .map(|f| f.region_id.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_protocol::{
        ViewerOcrBlock, ViewerRegionOperation, ViewerRegionResult, ViewerTranslation,
    };

    #[test]
    fn translated_block_replaces_ocr_box_without_double_overlay() {
        let mapper = RegionMapper::new(
            Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0)),
            false,
            false,
            0,
        );
        let state = ViewerState {
            region_show_ocr: true,
            region_show_translation: true,
            region_result: Some(ViewerRegionResult {
                job_id: "j1".to_owned(),
                region_id: "r1".to_owned(),
                operation: ViewerRegionOperation::OcrTranslate,
                ocr_blocks: vec![
                    ViewerOcrBlock {
                        x: 0.1,
                        y: 0.1,
                        width: 0.3,
                        height: 0.1,
                        text: "こんにちは".to_owned(),
                        confidence: 0.95,
                        language: Some("ja".to_owned()),
                    },
                    ViewerOcrBlock {
                        x: 0.5,
                        y: 0.5,
                        width: 0.2,
                        height: 0.1,
                        text: "SFX".to_owned(),
                        confidence: 0.88,
                        language: None,
                    },
                ],
                translations: vec![ViewerTranslation {
                    block_index: 0,
                    source_text: "こんにちは".to_owned(),
                    translated_text: "Xin chao".to_owned(),
                    source_language: "ja".to_owned(),
                    target_language: "vi".to_owned(),
                }],
                source_language: Some("ja".to_owned()),
                target_language: Some("vi".to_owned()),
            }),
            ..ViewerState::default()
        };
        let layout = layout_overlay(&state, Some(&mapper)).expect("layout");
        assert_eq!(layout.translations.len(), 1);
        assert_eq!(layout.translations[0].text, "Xin chao");
        assert_eq!(layout.ocr.len(), 1);
        assert_eq!(layout.ocr[0].text, "SFX");
        assert!(hit_test(&layout, layout.translations[0].rect.center()).is_some());
    }
}
