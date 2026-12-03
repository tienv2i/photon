//! Generic region plugin canvas overlay: selection rectangle, handles, region boxes,
//! and progress badge. Pure painting; nothing is baked into the page texture.

use std::collections::HashMap;

use egui::{Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind};
use fw_protocol::plugin::RegionJobResult;
use viewer_protocol::{PluginJobStatus, RegionToolState, ViewerPluginPanelState, ViewerState};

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
    pub selected: bool,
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

#[derive(Debug, Default, Clone)]
pub struct OverlayVisibility {
    pub show_primary: bool,
    pub show_secondary: bool,
}

impl OverlayVisibility {
    pub fn from_state_and_panel(
        state: &ViewerState,
        panel: Option<&ViewerPluginPanelState>,
    ) -> Self {
        let Some(panel) = panel else {
            return Self {
                show_primary: true,
                show_secondary: true,
            };
        };
        let Some(catalog) = state.plugin_catalog.as_ref() else {
            return Self {
                show_primary: true,
                show_secondary: true,
            };
        };
        let Some(summary) = catalog.find(&panel.plugin_id) else {
            return Self {
                show_primary: true,
                show_secondary: true,
            };
        };
        let labels = summary
            .contributions
            .sidebar_panels
            .iter()
            .find(|p| p.id == panel.panel_id)
            .and_then(|p| p.region_labels.as_ref());
        let show_primary = labels
            .and_then(|l| l.show_primary_overlay_param.as_deref())
            .is_none_or(|key| summary.param_bool(key, true));
        let show_secondary = labels
            .and_then(|l| l.show_secondary_overlay_param.as_deref())
            .is_none_or(|key| summary.param_bool(key, true));
        Self {
            show_primary,
            show_secondary,
        }
    }
}

/// Active plugin panel owning canvas region overlays (matches active panel, armed tool, or first panel with regions).
pub fn active_overlay_panel(state: &ViewerState) -> Option<&ViewerPluginPanelState> {
    if let Some(puid) = state.active_region_panel_id.as_deref()
        && let Some(panel) = state.plugin_panels.get(puid)
    {
        return Some(panel);
    }
    if let Some(puid) = state.region_tool.panel_unique_id()
        && let Some(panel) = state.plugin_panels.get(puid)
    {
        return Some(panel);
    }
    state
        .plugin_panels
        .values()
        .find(|panel| !panel.regions.is_empty() || panel.active_job.is_some())
}

#[allow(clippy::too_many_arguments)]
fn push_result_boxes(
    layout: &mut OverlayLayout,
    mapper: &RegionMapper,
    visibility: &OverlayVisibility,
    region_id: &str,
    frame_rect: Rect,
    is_full_page: bool,
    selected: bool,
    result: &RegionJobResult,
) {
    let mut translations_by_block: HashMap<usize, &str> = HashMap::new();
    if visibility.show_secondary {
        for seg in &result.translations {
            translations_by_block
                .entry(seg.block_index)
                .or_insert(seg.translated_text.as_str());
        }
    }

    if !is_full_page {
        if visibility.show_secondary && !result.translations.is_empty() {
            let joined = result
                .translations
                .iter()
                .map(|t| t.translated_text.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !joined.is_empty() {
                let rect = union_block_rects(
                    mapper,
                    result
                        .translations
                        .iter()
                        .filter_map(|t| result.ocr_blocks.get(t.block_index)),
                )
                .unwrap_or(frame_rect);
                layout.translations.push(OverlayBox {
                    region_id: region_id.to_owned(),
                    rect,
                    text: joined,
                    selected,
                });
                return;
            }
        }
        if visibility.show_primary && !result.ocr_blocks.is_empty() {
            let joined = result
                .ocr_blocks
                .iter()
                .map(|b| b.text.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !joined.is_empty() {
                let rect =
                    union_block_rects(mapper, result.ocr_blocks.iter()).unwrap_or(frame_rect);
                layout.ocr.push(OverlayBox {
                    region_id: region_id.to_owned(),
                    rect,
                    text: joined,
                    selected,
                });
            }
        }
        return;
    }

    for (idx, block) in result.ocr_blocks.iter().enumerate() {
        let rect = mapper.source_rect_to_canvas(SourceRegion {
            x: block.rect.x,
            y: block.rect.y,
            width: block.rect.width,
            height: block.rect.height,
        });
        if let Some(translated_text) = translations_by_block.get(&idx) {
            layout.translations.push(OverlayBox {
                region_id: region_id.to_owned(),
                rect,
                text: (*translated_text).to_owned(),
                selected,
            });
        } else if visibility.show_primary {
            layout.ocr.push(OverlayBox {
                region_id: region_id.to_owned(),
                rect,
                text: block.text.clone(),
                selected,
            });
        }
    }
}

fn union_block_rects<'a>(
    mapper: &RegionMapper,
    blocks: impl Iterator<Item = &'a fw_protocol::plugin::OcrBlock>,
) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for block in blocks {
        let r = mapper.source_rect_to_canvas(SourceRegion {
            x: block.rect.x,
            y: block.rect.y,
            width: block.rect.width,
            height: block.rect.height,
        });
        acc = Some(match acc {
            Some(prev) => prev.union(r),
            None => r,
        });
    }
    acc
}

/// Build overlay boxes from state. Returns `None` when the tool is inactive *and* there is no
/// active job or region entry, so an idle canvas pays nothing.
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
    let panel = active_overlay_panel(state);
    let has_regions = panel.is_some_and(|p| !p.regions.is_empty());
    let job_status = panel
        .and_then(|p| p.active_job.as_ref())
        .or(state.active_plugin_job.as_ref());
    if !capturing && dragging.is_none() && !has_regions && job_status.is_none() {
        return None;
    }
    let mut layout = OverlayLayout {
        selection: dragging,
        ..OverlayLayout::default()
    };
    let visibility = OverlayVisibility::from_state_and_panel(state, panel);
    let show_any = visibility.show_primary || visibility.show_secondary;
    if let Some(mapper) = mapper
        && show_any
        && let Some(panel) = panel
    {
        for (idx, entry) in panel.regions.iter().enumerate() {
            if !entry.visible {
                continue;
            }
            let frame_rect = mapper.source_rect_to_canvas(SourceRegion {
                x: entry.x,
                y: entry.y,
                width: entry.width,
                height: entry.height,
            });
            let selected = panel.selected_region_id.as_deref() == Some(entry.region_id.as_str());
            layout.frames.push(OverlayRegionFrame {
                region_id: entry.region_id.clone(),
                index_one_based: idx + 1,
                rect: frame_rect,
                selected,
            });
            if let Some(res) = &entry.result {
                let is_full_page = entry.width >= 0.95 && entry.height >= 0.95;
                push_result_boxes(
                    &mut layout,
                    mapper,
                    &visibility,
                    &entry.region_id,
                    frame_rect,
                    is_full_page,
                    selected,
                    res,
                );
            }
        }
    }
    layout.badge = match job_status {
        Some(PluginJobStatus::Running { stage, percent, .. }) => {
            let pct = percent.unwrap_or(0.0).clamp(0.0, 100.0);
            Some(format!("{stage} {pct:.0}%"))
        }
        Some(PluginJobStatus::Queued) => Some("queued".to_owned()),
        Some(PluginJobStatus::Failed { .. }) => Some("failed".to_owned()),
        _ => None,
    };
    Some(layout)
}

/// Paint the overlay layers (selection → covering OCR / translation masks → badge).
/// Returns the painted bounds of the currently selected region card/frame, if any.
pub fn paint_overlay(
    painter: &Painter,
    layout: &OverlayLayout,
    ppp: f32,
    fit_text_to_box: bool,
) -> Option<Rect> {
    let mut selected_anchor: Option<Rect> = None;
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
        let tag_font = FontId::proportional(10.5 * ppp);
        let galley = painter.layout_no_wrap(tag, tag_font, Color32::WHITE);
        let tag_size = galley.size() + egui::vec2(8.0, 2.0) * ppp;
        let tag_y = (frame.rect.top() - tag_size.y - 2.0 * ppp).max(0.0);
        let tag_bg = Rect::from_min_size(Pos2::new(frame.rect.left(), tag_y), tag_size);
        let bg_col = if frame.selected {
            SELECTION_STROKE
        } else {
            Color32::from_rgba_premultiplied(36, 40, 48, 220)
        };
        painter.rect_filled(tag_bg, 2.0, bg_col);
        painter.galley(
            tag_bg.min + egui::vec2(4.0, 1.0) * ppp,
            galley,
            Color32::WHITE,
        );
        if frame.selected {
            selected_anchor = Some(frame.rect);
        }
    }

    for is_selected_pass in [false, true] {
        for box_ in layout.ocr.iter().filter(|b| b.selected == is_selected_pass) {
            let painted = paint_covering_mask_box(
                painter,
                box_.rect,
                &box_.text,
                OCR_MASK_FILL,
                if box_.selected {
                    SELECTION_STROKE
                } else {
                    OCR_BOX_STROKE
                },
                hair,
                ppp,
                fit_text_to_box,
            );
            if box_.selected {
                selected_anchor = Some(painted);
            }
        }

        for box_ in layout
            .translations
            .iter()
            .filter(|b| b.selected == is_selected_pass)
        {
            let painted = paint_covering_mask_box(
                painter,
                box_.rect,
                &box_.text,
                TRANSLATION_MASK_FILL,
                if box_.selected {
                    SELECTION_STROKE
                } else {
                    TRANSLATION_STROKE
                },
                hair,
                ppp,
                fit_text_to_box,
            );
            if box_.selected {
                selected_anchor = Some(painted);
            }
        }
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
    selected_anchor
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
) -> Rect {
    if text.trim().is_empty() {
        painter.rect_filled(rect, 4.0, fill);
        painter.rect_stroke(
            rect,
            4.0,
            Stroke::new(hair, stroke_color),
            StrokeKind::Inside,
        );
        return rect;
    }

    let pad = (6.0 * ppp).max(3.0);
    let min_card_w = 136.0 * ppp;
    let card_w = rect.width().max(min_card_w);
    let mut card_rect = Rect::from_min_size(rect.min, egui::vec2(card_w, rect.height()));
    let inner_w = (card_rect.width() - pad * 2.0).max(20.0);
    let font = fit_mask_font(
        painter,
        text,
        Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(inner_w, card_rect.height().max(24.0 * ppp)),
        ),
        ppp,
        fit_text_to_box,
    );
    let galley = painter.layout(text.to_owned(), font, MASK_TEXT_COLOR, inner_w);
    let needed_h = galley.size().y + pad * 2.0;
    if needed_h > card_rect.height() {
        card_rect.max.y = card_rect.min.y + needed_h;
    }

    painter.rect_filled(card_rect, 4.0, fill);
    painter.rect_stroke(
        card_rect,
        4.0,
        Stroke::new(hair, stroke_color),
        StrokeKind::Inside,
    );
    let inner = card_rect.shrink(pad);
    let clipped = painter.with_clip_rect(inner);
    let dy = ((inner.height() - galley.size().y) * 0.5).max(0.0);
    clipped.galley(
        inner.left_top() + egui::vec2(0.0, dy),
        galley,
        MASK_TEXT_COLOR,
    );
    card_rect
}

fn fit_mask_font(
    painter: &Painter,
    text: &str,
    inner: Rect,
    ppp: f32,
    fit_text_to_box: bool,
) -> FontId {
    let base_size = 13.5 * ppp;
    if !fit_text_to_box {
        return FontId::proportional(base_size);
    }
    let min_size = 12.0 * ppp;
    let max_size = (inner.height() * 0.55).clamp(min_size, 18.0 * ppp);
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
    use fw_protocol::plugin::{OcrBlock, RegionOperation, SourceRect, TranslationSegment};
    use viewer_protocol::PluginRegionEntry;

    #[test]
    fn translated_block_replaces_ocr_box_without_double_overlay() {
        let mapper = RegionMapper::new(
            Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0)),
            false,
            false,
            0,
        );
        let puid = "plugin:photon.ocr-translate:ocr_translate".to_owned();
        let mut state = ViewerState {
            active_region_panel_id: Some(puid.clone()),
            ..ViewerState::default()
        };
        state.plugin_panels.insert(
            puid.clone(),
            ViewerPluginPanelState {
                unique_id: puid,
                plugin_id: "photon.ocr-translate".to_owned(),
                panel_id: "ocr_translate".to_owned(),
                regions: vec![PluginRegionEntry {
                    region_id: "r1".to_owned(),
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                    visible: true,
                    status: PluginJobStatus::Done,
                    error_message: None,
                    result: Some(RegionJobResult {
                        operation: RegionOperation::OcrTranslate,
                        ocr_blocks: vec![
                            OcrBlock {
                                rect: SourceRect {
                                    x: 0.1,
                                    y: 0.1,
                                    width: 0.3,
                                    height: 0.1,
                                },
                                text: "こんにちは".to_owned(),
                                confidence: 0.95,
                                language: Some("ja".to_owned()),
                            },
                            OcrBlock {
                                rect: SourceRect {
                                    x: 0.5,
                                    y: 0.5,
                                    width: 0.2,
                                    height: 0.1,
                                },
                                text: "SFX".to_owned(),
                                confidence: 0.88,
                                language: None,
                            },
                        ],
                        translations: vec![TranslationSegment {
                            block_index: 0,
                            source_text: "こんにちは".to_owned(),
                            translated_text: "Xin chao".to_owned(),
                            source_language: "ja".to_owned(),
                            target_language: "vi".to_owned(),
                        }],
                        source_language: Some("ja".to_owned()),
                        target_language: Some("vi".to_owned()),
                    }),
                }],
                selected_region_id: Some("r1".to_owned()),
                ..ViewerPluginPanelState::default()
            },
        );
        let layout = layout_overlay(&state, Some(&mapper)).expect("layout");
        assert_eq!(layout.translations.len(), 1);
        assert_eq!(layout.translations[0].text, "Xin chao");
        assert_eq!(layout.ocr.len(), 1);
        assert_eq!(layout.ocr[0].text, "SFX");
        assert!(hit_test(&layout, layout.translations[0].rect.center()).is_some());
    }

    #[test]
    fn subregion_blocks_merge_into_single_readable_overlay_box() {
        let mapper = RegionMapper::new(
            Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0)),
            false,
            false,
            0,
        );
        let puid = "plugin:photon.ocr-translate:ocr_translate".to_owned();
        let mut state = ViewerState {
            active_region_panel_id: Some(puid.clone()),
            ..ViewerState::default()
        };
        state.plugin_panels.insert(
            puid.clone(),
            ViewerPluginPanelState {
                unique_id: puid,
                plugin_id: "photon.ocr-translate".to_owned(),
                panel_id: "ocr_translate".to_owned(),
                regions: vec![PluginRegionEntry {
                    region_id: "r_sub".to_owned(),
                    x: 0.1,
                    y: 0.1,
                    width: 0.25,
                    height: 0.2,
                    visible: true,
                    status: PluginJobStatus::Done,
                    error_message: None,
                    result: Some(RegionJobResult {
                        operation: RegionOperation::Ocr,
                        ocr_blocks: vec![
                            OcrBlock {
                                rect: SourceRect {
                                    x: 0.12,
                                    y: 0.12,
                                    width: 0.15,
                                    height: 0.04,
                                },
                                text: "FOR".to_owned(),
                                confidence: 0.96,
                                language: Some("en".to_owned()),
                            },
                            OcrBlock {
                                rect: SourceRect {
                                    x: 0.11,
                                    y: 0.17,
                                    width: 0.20,
                                    height: 0.04,
                                },
                                text: "EXAMPLE,".to_owned(),
                                confidence: 0.95,
                                language: Some("en".to_owned()),
                            },
                        ],
                        translations: vec![],
                        source_language: Some("en".to_owned()),
                        target_language: None,
                    }),
                }],
                selected_region_id: Some("r_sub".to_owned()),
                ..ViewerPluginPanelState::default()
            },
        );
        let layout = layout_overlay(&state, Some(&mapper)).expect("layout");
        assert_eq!(layout.ocr.len(), 1);
        assert_eq!(layout.ocr[0].text, "FOR EXAMPLE,");
        assert!(layout.ocr[0].selected);
    }
}
