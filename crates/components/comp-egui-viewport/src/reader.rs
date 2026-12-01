//! Pure Manga dual-spread and Manhwa continuous-vertical strip geometry helpers.
//!
//! Zero framework, decoder, or application-specific state dependencies.

use egui::{Pos2, Rect, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManhwaFitKind {
    Auto,
    Width,
    Original,
}

/// Partition an ordered collection of `count` pages into Manga/Book spreads:
/// - When `separate_cover` is `true` and `count > 1`, page `0` stands alone as `[0]`.
/// - Landscape pages (`w > h`) stand alone as 1-page spreads.
/// - Adjacent non-landscape pages pair as `[i, i + 1]`.
pub fn compute_dual_spreads(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    separate_cover: bool,
) -> Vec<Vec<usize>> {
    if count == 0 {
        return Vec::new();
    }
    let is_landscape = |idx: usize| -> bool {
        sizes
            .get(idx)
            .and_then(|s| *s)
            .is_some_and(|[w, h]| w > 0 && h > 0 && w > h)
    };
    let mut spreads = Vec::new();
    let mut i = 0;
    if separate_cover && count > 1 {
        spreads.push(vec![0]);
        i = 1;
    }
    while i < count {
        if is_landscape(i) || i + 1 >= count || is_landscape(i + 1) {
            spreads.push(vec![i]);
            i += 1;
        } else {
            spreads.push(vec![i, i + 1]);
            i += 2;
        }
    }
    spreads
}

/// Resolve left and right page indices for the spread containing `current_index`.
///
/// When `manga_rtl` is `true`, paired spreads place the later page on the left and the
/// earlier page on the right (`(Some(b), Some(a))`).
pub fn dual_spread_slots(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    current_index: Option<usize>,
    separate_cover: bool,
    manga_rtl: bool,
) -> (Option<usize>, Option<usize>) {
    let spreads = compute_dual_spreads(count, sizes, separate_cover);
    if spreads.is_empty() {
        return (None, None);
    }
    let cur = current_index.unwrap_or(0).min(count - 1);
    let spread = spreads
        .iter()
        .find(|sp| sp.contains(&cur))
        .unwrap_or(&spreads[0]);
    if spread.len() == 1 {
        (Some(spread[0]), None)
    } else if manga_rtl {
        (Some(spread[1]), Some(spread[0]))
    } else {
        (Some(spread[0]), Some(spread[1]))
    }
}

/// Step backward (`delta < 0`) or forward (`delta > 0`) by whole spreads and return the
/// primary page index of the destination spread.
pub fn step_dual_spread_index(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    current_index: Option<usize>,
    separate_cover: bool,
    delta: isize,
) -> Option<usize> {
    let spreads = compute_dual_spreads(count, sizes, separate_cover);
    if spreads.is_empty() {
        return None;
    }
    let cur = current_index.unwrap_or(0).min(count - 1);
    let cur_sp = spreads.iter().position(|sp| sp.contains(&cur)).unwrap_or(0) as isize;
    let next_sp = (cur_sp + delta).rem_euclid(spreads.len() as isize) as usize;
    spreads.get(next_sp).and_then(|sp| sp.first().copied())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DualSpreadLayout {
    pub left_rect: Rect,
    pub right_rect: Option<Rect>,
    pub bounds_rect: Rect,
    pub effective_pixel_scale: f32,
}

/// Compute screen coordinates for a single- or double-page spread centered in `fit_rect`.
#[allow(clippy::too_many_arguments)]
pub fn compute_dual_page_rects(
    fit_rect: Rect,
    left_vis_px: [u32; 2],
    right_vis_px: Option<[u32; 2]>,
    gap_pt: f32,
    zoom: f32,
    pan_pt: [f32; 2],
    fit_to_window: bool,
    pixels_per_point: f32,
) -> DualSpreadLayout {
    let ppp = pixels_per_point.max(0.5);
    let gap = gap_pt.max(0.0);
    let lw = left_vis_px[0].max(1) as f32;
    let lh = left_vis_px[1].max(1) as f32;

    let (rw_norm, has_right) = match right_vis_px {
        Some([rw, rh]) if rw > 0 && rh > 0 => ((rw as f32) * (lh / (rh as f32)), true),
        _ => (0.0, false),
    };
    let active_gap = if has_right { gap } else { 0.0 };
    let total_w_px = lw + rw_norm;

    let avail_w_px = ((fit_rect.width() - active_gap).max(1.0)) * ppp;
    let avail_h_px = fit_rect.height().max(1.0) * ppp;
    let fit_scale = (avail_w_px / total_w_px)
        .min(avail_h_px / lh)
        .clamp(0.01, 64.0);

    let effective_pixel_scale = if fit_to_window {
        (fit_scale * zoom.clamp(0.05, 64.0)).clamp(0.01, 64.0)
    } else {
        zoom.clamp(0.05, 64.0)
    };
    let draw_scale = effective_pixel_scale / ppp;

    let left_w_pt = lw * draw_scale;
    let right_w_pt = rw_norm * draw_scale;
    let draw_h_pt = lh * draw_scale;
    let total_draw_w_pt = left_w_pt + right_w_pt + active_gap;

    let center = Pos2::new(
        fit_rect.center().x + pan_pt[0],
        fit_rect.center().y + pan_pt[1],
    );
    let min_x = center.x - total_draw_w_pt * 0.5;
    let min_y = center.y - draw_h_pt * 0.5;

    let left_rect = Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(left_w_pt, draw_h_pt));
    let right_rect = if has_right {
        Some(Rect::from_min_size(
            Pos2::new(left_rect.right() + active_gap, min_y),
            Vec2::new(right_w_pt, draw_h_pt),
        ))
    } else {
        None
    };
    let bounds_rect = Rect::from_min_size(
        Pos2::new(min_x, min_y),
        Vec2::new(total_draw_w_pt, draw_h_pt),
    );
    DualSpreadLayout {
        left_rect,
        right_rect,
        bounds_rect,
        effective_pixel_scale,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ManhwaPageSlot {
    pub index: usize,
    pub y_top: f32,
    pub width: f32,
    pub height: f32,
}

impl ManhwaPageSlot {
    pub fn y_bottom(self) -> f32 {
        self.y_top + self.height
    }
}

/// Compute contiguous vertical stack coordinates for Manhwa scroll mode.
/// Returns `(column_width_pt, total_height_pt, slots)`.
pub fn compute_manhwa_strip_layout(
    avail_w_pt: f32,
    pixels_per_point: f32,
    sizes: &[Option<[u32; 2]>],
    fit_kind: ManhwaFitKind,
    zoom: f32,
    gap_pt: f32,
) -> (f32, f32, Vec<ManhwaPageSlot>) {
    let ppp = pixels_per_point.max(0.5);
    let avail_w = avail_w_pt.max(200.0);
    let gap = gap_pt.max(0.0);

    let mut widths: Vec<f32> = sizes
        .iter()
        .take(24)
        .filter_map(|s| *s)
        .map(|[w, _]| (w.max(1) as f32) / ppp)
        .filter(|w| *w > 0.0)
        .collect();
    widths.sort_by(|a, b| a.total_cmp(b));
    let median_w = widths.get(widths.len() / 2).copied().unwrap_or(0.0);

    let base_col_w = match fit_kind {
        ManhwaFitKind::Width => avail_w,
        ManhwaFitKind::Original => {
            if median_w > 0.0 {
                median_w
            } else {
                avail_w
            }
        }
        ManhwaFitKind::Auto => {
            if median_w > 0.0 {
                median_w.max(320.0).min(avail_w)
            } else {
                avail_w
            }
        }
    };
    let col_w = (base_col_w * zoom.clamp(0.2, 6.0)).max(180.0);

    let mut y = 0.0f32;
    let mut slots = Vec::with_capacity(sizes.len());
    for (idx, sz) in sizes.iter().enumerate() {
        let aspect = sz
            .filter(|[w, h]| *w > 0 && *h > 0)
            .map(|[w, h]| ((h as f32) / (w as f32)).clamp(0.15, 16.0))
            .unwrap_or(1.4);
        let h = (col_w * aspect).max(64.0);
        if idx > 0 {
            y += gap;
        }
        slots.push(ManhwaPageSlot {
            index: idx,
            y_top: y,
            width: col_w,
            height: h,
        });
        y += h;
    }
    (col_w, y, slots)
}

/// Map the vertical center coordinate of the Manhwa viewport to the page index under it.
pub fn manhwa_index_at_y(slots: &[ManhwaPageSlot], center_y: f32, gap_pt: f32) -> Option<usize> {
    if slots.is_empty() {
        return None;
    }
    let gap = gap_pt.max(0.0);
    for (i, slot) in slots.iter().enumerate() {
        if center_y < slot.y_bottom() + gap * 0.5 || i + 1 == slots.len() {
            return Some(slot.index);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_spreads_handle_cover_landscape_and_rtl_pairing() {
        let sizes = vec![
            Some([800, 1200]), // 0 cover portrait
            Some([800, 1200]), // 1 portrait
            Some([800, 1200]), // 2 portrait
            Some([1600, 900]), // 3 landscape solo
            Some([800, 1200]), // 4 portrait trailing
        ];
        assert_eq!(
            compute_dual_spreads(sizes.len(), &sizes, true),
            vec![vec![0], vec![1, 2], vec![3], vec![4]]
        );
        assert_eq!(
            compute_dual_spreads(sizes.len(), &sizes, false),
            vec![vec![0, 1], vec![2], vec![3], vec![4]]
        );
        assert_eq!(
            dual_spread_slots(sizes.len(), &sizes, Some(1), true, true),
            (Some(2), Some(1))
        );
        assert_eq!(
            dual_spread_slots(sizes.len(), &sizes, Some(1), true, false),
            (Some(1), Some(2))
        );
        assert_eq!(
            step_dual_spread_index(sizes.len(), &sizes, Some(1), true, 1),
            Some(3)
        );
        assert_eq!(
            step_dual_spread_index(sizes.len(), &sizes, Some(3), true, -1),
            Some(1)
        );
    }

    #[test]
    fn manhwa_strip_computes_contiguous_offsets_and_hit_index() {
        let sizes = vec![Some([800, 1600]), Some([800, 800]), None];
        let (col_w, total_h, slots) =
            compute_manhwa_strip_layout(800.0, 1.0, &sizes, ManhwaFitKind::Width, 1.0, 10.0);
        assert!((col_w - 800.0).abs() < 1e-3);
        assert_eq!(slots.len(), 3);
        assert!((slots[0].y_top - 0.0).abs() < 1e-3);
        assert!((slots[0].height - 1600.0).abs() < 1e-3);
        assert!((slots[1].y_top - 1610.0).abs() < 1e-3);
        assert!((slots[1].height - 800.0).abs() < 1e-3);
        assert!(total_h > 2400.0);
        assert_eq!(manhwa_index_at_y(&slots, 400.0, 10.0), Some(0));
        assert_eq!(manhwa_index_at_y(&slots, 1900.0, 10.0), Some(1));
        assert_eq!(manhwa_index_at_y(&slots, 3000.0, 10.0), Some(2));
    }
}
