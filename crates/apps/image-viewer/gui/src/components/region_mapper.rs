//! Canvas ↔ source coordinate mapping for the region OCR tool (Single page MVP).
//!
//! The canvas paints the decoded page into `image_rect` after flip and rotation transforms;
//! the plugin snapshot is cropped from the *oriented source pixels*. This mapper inverts the
//! same transform chain so a canvas drag produces a normalized `0..1` source rectangle.
//!
//! Dual spread and vertical strip mapping land in a later phase; [`RegionMapper::unsupported_dual`]
//! documents the deliberate gap instead of guessing coordinates.

use egui::{Pos2, Rect};

/// Minimum drag edge in points before a selection counts (matches the plan threshold).
pub const MIN_REGION_EDGE_PT: f32 = 24.0;

/// A normalized selection in source space (`0..1`, origin top-left, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceRegion {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl SourceRegion {
    pub fn clamped(self) -> Self {
        let x = self.x.clamp(0.0, 1.0);
        let y = self.y.clamp(0.0, 1.0);
        Self {
            x,
            y,
            width: self.width.clamp(0.0, 1.0 - x),
            height: self.height.clamp(0.0, 1.0 - y),
        }
    }

    pub fn is_degenerate(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
}

/// Maps between canvas points and the normalized source rectangle of one painted page.
#[derive(Debug, Clone, Copy)]
pub struct RegionMapper {
    pub image_rect: Rect,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Clockwise rotation in degrees (must be a multiple of 90; others are normalized).
    pub rotation_deg: i32,
}

impl RegionMapper {
    pub fn new(image_rect: Rect, flip_h: bool, flip_v: bool, rotation_deg: i32) -> Self {
        Self {
            image_rect,
            flip_h,
            flip_v,
            rotation_deg: normalize_quarters(rotation_deg) * 90,
        }
    }

    pub fn quarters(&self) -> i32 {
        normalize_quarters(self.rotation_deg)
    }

    pub fn is_usable(&self) -> bool {
        self.image_rect.width() > 1.0 && self.image_rect.height() > 1.0
    }

    /// Canvas point → normalized source point (unclamped; callers clamp).
    pub fn canvas_to_source(&self, p: Pos2) -> Pos2 {
        let size = self.image_rect.size();
        let mut u = (p.x - self.image_rect.min.x) / size.x.max(f32::EPSILON);
        let mut v = (p.y - self.image_rect.min.y) / size.y.max(f32::EPSILON);
        if self.flip_h {
            u = 1.0 - u;
        }
        if self.flip_v {
            v = 1.0 - v;
        }
        let (su, sv) = inverse_rotate(u, v, self.quarters());
        Pos2::new(su, sv)
    }

    /// Normalized source point → canvas point.
    pub fn source_to_canvas(&self, s: Pos2) -> Pos2 {
        let (u, v) = rotate(s.x, s.y, self.quarters());
        let u = if self.flip_h { 1.0 - u } else { u };
        let v = if self.flip_v { 1.0 - v } else { v };
        let size = self.image_rect.size();
        Pos2::new(
            self.image_rect.min.x + u * size.x,
            self.image_rect.min.y + v * size.y,
        )
    }

    /// Normalize two canvas corners into a source region (orientation-independent ordering).
    pub fn canvas_rect_to_source(&self, a: Pos2, b: Pos2) -> SourceRegion {
        let p0 = self.canvas_to_source(a);
        let p1 = self.canvas_to_source(b);
        let (x0, x1) = (p0.x.min(p1.x), p0.x.max(p1.x));
        let (y0, y1) = (p0.y.min(p1.y), p0.y.max(p1.y));
        SourceRegion {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
        .clamped()
    }

    /// Source region → canvas rect (used by the overlay to draw boxes back on the page).
    pub fn source_rect_to_canvas(&self, region: SourceRegion) -> Rect {
        let a = self.source_to_canvas(Pos2::new(region.x, region.y));
        let b = self.source_to_canvas(Pos2::new(region.x + region.width, region.y + region.height));
        Rect::from_two_pos(a, b)
    }
}

fn normalize_quarters(deg: i32) -> i32 {
    let q = (deg as f32 / 90.0).round() as i32;
    q.rem_euclid(4)
}

/// Rotate normalized `(u, v)` clockwise by `quarters * 90°`, matching the paint transform.
fn rotate(u: f32, v: f32, quarters: i32) -> (f32, f32) {
    match quarters.rem_euclid(4) {
        1 => (1.0 - v, u),
        2 => (1.0 - u, 1.0 - v),
        3 => (v, 1.0 - u),
        _ => (u, v),
    }
}

fn inverse_rotate(u: f32, v: f32, quarters: i32) -> (f32, f32) {
    match quarters.rem_euclid(4) {
        1 => (v, 1.0 - u),
        2 => (1.0 - u, 1.0 - v),
        3 => (1.0 - v, u),
        _ => (u, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Vec2;

    fn mapper(rot: i32, flip_h: bool, flip_v: bool) -> RegionMapper {
        RegionMapper::new(
            Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(400.0, 200.0)),
            flip_h,
            flip_v,
            rot,
        )
    }

    #[test]
    fn corners_round_trip_without_transform() {
        let m = mapper(0, false, false);
        let src = m.canvas_to_source(Pos2::new(300.0, 150.0));
        assert!((src.x - 0.5).abs() < 1e-6 && (src.y - 0.5).abs() < 1e-6);
        let back = m.source_to_canvas(src);
        assert!((back.x - 300.0).abs() < 1e-4 && (back.y - 150.0).abs() < 1e-4);
    }

    #[test]
    fn flips_mirror_the_source_mapping() {
        let m = mapper(0, true, true);
        let src = m.canvas_to_source(Pos2::new(100.0, 50.0));
        assert!((src.x - 1.0).abs() < 1e-6 && (src.y - 1.0).abs() < 1e-6);
    }

    #[test]
    fn quarter_rotation_inverts_exactly() {
        for q in 0..4 {
            let m = mapper(q * 90, false, false);
            for p in [
                Pos2::new(100.0, 50.0),
                Pos2::new(500.0, 250.0),
                Pos2::new(233.0, 111.0),
            ] {
                let back = m.source_to_canvas(m.canvas_to_source(p));
                assert!((back.x - p.x).abs() < 1e-3, "q={q} x {}", back.x);
                assert!((back.y - p.y).abs() < 1e-3, "q={q} y {}", back.y);
            }
        }
    }

    #[test]
    fn drag_rect_normalizes_regardless_of_drag_direction() {
        let m = mapper(0, false, false);
        let a = Pos2::new(400.0, 200.0);
        let b = Pos2::new(200.0, 100.0);
        let region = m.canvas_rect_to_source(a, b);
        assert!((region.x - 0.25).abs() < 1e-6);
        assert!((region.y - 0.25).abs() < 1e-6);
        assert!((region.width - 0.5).abs() < 1e-6);
        assert!((region.height - 0.5).abs() < 1e-6);
        assert!(!region.is_degenerate());
    }

    #[test]
    fn region_outside_the_page_is_clamped() {
        let m = mapper(0, false, false);
        let region = m.canvas_rect_to_source(Pos2::new(-200.0, -200.0), Pos2::new(150.0, 60.0));
        assert_eq!(region.x, 0.0);
        assert_eq!(region.y, 0.0);
        assert!((region.width - 0.875).abs() < 1e-6);
        assert!((region.height - 1.0).abs() < 1e-6);
        assert!(region.x + region.width <= 1.0 + 1e-6);
    }

    #[test]
    fn source_rect_maps_back_onto_the_page() {
        let m = mapper(0, false, false);
        let rect = m.source_rect_to_canvas(SourceRegion {
            x: 0.25,
            y: 0.5,
            width: 0.5,
            height: 0.25,
        });
        assert!((rect.min.x - 200.0).abs() < 1e-4);
        assert!((rect.min.y - 150.0).abs() < 1e-4);
        assert!((rect.width() - 200.0).abs() < 1e-4);
        assert!((rect.height() - 50.0).abs() < 1e-4);
    }
}
