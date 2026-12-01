//! Focused `egui` component helpers:
//! - Pure fit/zoom/pan viewport geometry math (`compute_viewport_transform`)
//! - Content-generation-keyed texture cache (`GenerationTextureCache`)
//! - Real `egui 0.37` viewport screenshot callback helper (`request_viewport_screenshot`)
//! - Lightweight semantic descriptor collector (`SemanticCollector`)
//!
//! Zero framework (`fw-*`), app (`viewer-*`), or `eframe` shell wrapper dependencies.

pub mod reader;
pub mod thumb_pool;
pub mod tiled;
pub mod window_control;

use egui::{
    Color32, ColorImage, Context, Event, InputState, MouseWheelUnit, Pos2, Rect, TextureFilter,
    TextureHandle, TextureOptions, TouchPhase, Vec2,
};

pub use reader::{
    DualSpreadLayout, ManhwaFitKind, ManhwaPageSlot, compute_dual_page_rects, compute_dual_spreads,
    compute_manhwa_strip_layout, dual_spread_slots, manhwa_index_at_y, step_dual_spread_index,
};
pub use thumb_pool::{DEFAULT_THUMB_UPLOADS_PER_FRAME, ThumbTextureKey, ThumbnailTexturePool};
pub use tiled::{
    MAX_TILE_UPLOADS_PER_FRAME, MutableTiledPaintCtx, MutableTiledRenderReport,
    OVERVIEW_TEXTURE_OPTIONS, PaddedTileUpload, TILE_TEXTURE_OPTIONS, TILE_TEXTURE_OPTIONS_NEAREST,
    TileKey, TiledPaintCtx, TiledRenderReport, TiledViewportPool, VIEWPORT_TILE_CONTENT_PX,
    VIEWPORT_TILE_GUARD_PX, VIEWPORT_TILE_SIZE_PX, tile_texture_options_for_scale,
};
pub use window_control::{
    WindowCommandController, WindowCommandOutcome, WindowCommandSpec, WindowControlKind,
    WindowGeometrySnapshot, WindowResizeSpec, WindowResizeUnit, snapshot_geometry,
};

/// Inputs for calculating a DPI-aware initial window size that fits both an image
/// and the monitor's usable work area without clipping toolbars or overflowing the display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartupWindowFitInput {
    pub image_size_px: [u32; 2],
    pub monitor_size_pt: [f32; 2],
    pub pixels_per_point: f32,
    pub chrome_size_pt: [f32; 2],
    pub max_screen_fraction: f32,
    pub min_window_pt: [f32; 2],
}

/// Result of [`compute_startup_window_fit`] in logical `egui` points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartupWindowFitResult {
    pub target_window_pt: [f32; 2],
    pub fit_canvas_pt: [f32; 2],
    pub image_fit_scale: f32,
}

/// Compute a clean startup window size matching an image's aspect ratio at `1:1` physical pixel
/// clarity when it fits comfortably on screen, or downscaling proportionally inside
/// `monitor_size_pt * max_screen_fraction` when oversized.
pub fn compute_startup_window_fit(input: StartupWindowFitInput) -> StartupWindowFitResult {
    let ppp = input.pixels_per_point.clamp(0.5, 4.0);
    let img_w_pt = (input.image_size_px[0].max(1) as f32) / ppp;
    let img_h_pt = (input.image_size_px[1].max(1) as f32) / ppp;

    let min_win_w = input.min_window_pt[0].max(240.0);
    let min_win_h = input.min_window_pt[1].max(180.0);
    let chrome_w = input.chrome_size_pt[0].max(0.0);
    let chrome_h = input.chrome_size_pt[1].max(0.0);

    let frac = input.max_screen_fraction.clamp(0.50, 0.96);
    let mon_w = input.monitor_size_pt[0].max(min_win_w);
    let mon_h = input.monitor_size_pt[1].max(min_win_h);

    let max_win_w = (mon_w * frac).max(min_win_w);
    let max_win_h = (mon_h * frac).max(min_win_h);
    let max_canvas_w = (max_win_w - chrome_w).max(200.0);
    let max_canvas_h = (max_win_h - chrome_h).max(160.0);

    let shrink = (max_canvas_w / img_w_pt)
        .min(max_canvas_h / img_h_pt)
        .min(1.0);
    let fit_canvas_w = img_w_pt * shrink;
    let fit_canvas_h = img_h_pt * shrink;

    let target_w = (fit_canvas_w + chrome_w)
        .clamp(min_win_w, max_win_w)
        .round();
    let target_h = (fit_canvas_h + chrome_h)
        .clamp(min_win_h, max_win_h)
        .round();

    StartupWindowFitResult {
        target_window_pt: [target_w, target_h],
        fit_canvas_pt: [fit_canvas_w, fit_canvas_h],
        image_fit_scale: shrink,
    }
}

pub const EDGE_NAV_ZONE_WIDTH: f32 = 56.0;

/// Shrinks `canvas_rect` vertically by `(top_inset_pt, bottom_inset_pt)` without inverting
/// so fit-to-window centering leaves clear room for overlay top toolbars and bottom status bars.
pub fn compute_safe_fit_rect(canvas_rect: Rect, top_inset_pt: f32, bottom_inset_pt: f32) -> Rect {
    let min_y = (canvas_rect.top() + top_inset_pt.max(0.0)).min(canvas_rect.center().y);
    let max_y = (canvas_rect.bottom() - bottom_inset_pt.max(0.0)).max(min_y + 1.0);
    Rect::from_min_max(
        Pos2::new(canvas_rect.left(), min_y),
        Pos2::new(canvas_rect.right(), max_y),
    )
}

/// Returns `(top_overlaps, bottom_overlaps)` indicating whether the rendered `image_rect`
/// intrudes into `top_bar_rect` or `bottom_bar_rect` (with a `0.5 pt` tolerance so exact
/// safe-fit abutment does not hide chrome prematurely).
pub fn compute_top_bottom_bar_overlap(
    image_rect: Rect,
    top_bar_rect: Rect,
    bottom_bar_rect: Rect,
) -> (bool, bool) {
    const EPS: f32 = 0.5;
    let top_overlaps = image_rect.top() < (top_bar_rect.bottom() - EPS)
        && image_rect.bottom() > top_bar_rect.top();
    let bottom_overlaps = image_rect.bottom() > (bottom_bar_rect.top() + EPS)
        && image_rect.top() < bottom_bar_rect.bottom();
    (top_overlaps, bottom_overlaps)
}

/// Returns `(left_overlaps, right_overlaps)` indicating whether the rendered image rect
/// intersects the left (`[left, left + zone_w]`) or right (`[right - zone_w, right]`)
/// edge navigation button zones of `canvas_rect`.
///
/// When `false`, the corresponding edge button stays always visible; when `true`, it hides
/// by default so artwork stays unobstructed and reveals on hover.
pub fn compute_edge_nav_overlap(canvas_rect: Rect, image_rect: Rect, zone_w: f32) -> (bool, bool) {
    let zw = zone_w.max(0.0);
    let left_overlaps =
        image_rect.left() < canvas_rect.left() + zw && image_rect.right() > canvas_rect.left();
    let right_overlaps =
        image_rect.right() > canvas_rect.right() - zw && image_rect.left() < canvas_rect.right();
    (left_overlaps, right_overlaps)
}

/// Extracts the raw (unsmoothed, zero-decay) vertical wheel delta in logical points from
/// `egui::InputState::events` for the current frame.
pub fn raw_wheel_scroll_y(input: &InputState) -> f32 {
    let mut sum = 0.0_f32;
    for ev in &input.events {
        if let Event::MouseWheel {
            unit, delta, phase, ..
        } = ev
        {
            if matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
                continue;
            }
            let dy = match unit {
                MouseWheelUnit::Point => delta.y,
                MouseWheelUnit::Line => delta.y * 50.0,
                MouseWheelUnit::Page => delta.y * 200.0,
            };
            if dy.is_finite() {
                sum += dy;
            }
        }
    }
    sum
}

/// Compute an FPS-independent multiplicative zoom factor from raw scroll wheel delta
/// (from [`raw_wheel_scroll_y`], zero on decay frames) and touchpad/gesture `pinch_zoom_delta`.
///
/// Using a logarithmic exponent on `raw_scroll_y` guarantees that one discrete mouse wheel
/// notch (`~50 pt`) and `N` finer touchpad events summing to the same delta produce the
/// exact same cumulative zoom factor regardless of frame rate.
pub fn compute_scroll_zoom_factor(raw_scroll_y: f32, pinch_zoom_delta: f32) -> Option<f32> {
    const PX_PER_STEP: f32 = 50.0;
    const BASE_STEP: f32 = 1.12;
    const MAX_STEP: f32 = 4.0;

    let mut factor = 1.0_f32;
    let has_pinch_or_ctrl_zoom =
        pinch_zoom_delta.is_finite() && (pinch_zoom_delta - 1.0).abs() > 1e-3;
    if has_pinch_or_ctrl_zoom {
        factor *= pinch_zoom_delta.clamp(0.25, 4.0);
    } else if raw_scroll_y.is_finite() && raw_scroll_y.abs() > 0.01 {
        let step = (raw_scroll_y / PX_PER_STEP).clamp(-MAX_STEP, MAX_STEP);
        factor *= BASE_STEP.powf(step);
    }
    if (factor - 1.0).abs() > 1e-4 {
        Some(factor)
    } else {
        None
    }
}

/// Computed placement of an image inside an `egui` canvas rect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportTransform {
    pub fit_scale: f32,
    pub effective_scale: f32,
    pub image_rect: Rect,
}

impl ViewportTransform {
    /// Convert a screen-space logical `egui` point into unclamped image-pixel coordinates.
    #[inline]
    pub fn screen_to_image_px(&self, screen_pos: Pos2) -> Vec2 {
        let scale = self.effective_scale.max(1e-6);
        Vec2::new(
            (screen_pos.x - self.image_rect.left()) / scale,
            (screen_pos.y - self.image_rect.top()) / scale,
        )
    }

    /// Convert unclamped image-pixel coordinates into screen-space logical `egui` coordinates.
    #[inline]
    pub fn image_to_screen_pos(&self, image_px: Vec2) -> Pos2 {
        Pos2::new(
            self.image_rect.left() + image_px.x * self.effective_scale,
            self.image_rect.top() + image_px.y * self.effective_scale,
        )
    }
}

/// Compute fit scale, effective scale (`fit_scale * zoom` when `fit_to_window` else `zoom / ppp`),
/// and centered + panned destination rectangle.
pub fn compute_viewport_transform_dpi(
    canvas_rect: Rect,
    image_size: [u32; 2],
    zoom: f32,
    pan: [f32; 2],
    fit_to_window: bool,
    pixels_per_point: f32,
) -> ViewportTransform {
    let img_w = (image_size[0].max(1)) as f32;
    let img_h = (image_size[1].max(1)) as f32;
    let avail_w = canvas_rect.width().max(1.0);
    let avail_h = canvas_rect.height().max(1.0);
    let ppp = pixels_per_point.clamp(0.5, 4.0);

    let fit_scale = (avail_w / img_w).min(avail_h / img_h).clamp(0.001, 64.0);
    let clamped_zoom = zoom.clamp(0.05, 64.0);
    let effective_scale = if fit_to_window {
        fit_scale * clamped_zoom
    } else {
        clamped_zoom / ppp
    };

    let draw_size = Vec2::new(img_w * effective_scale, img_h * effective_scale);
    let center = canvas_rect.center() + Vec2::new(pan[0], pan[1]);
    let image_rect = Rect::from_center_size(center, draw_size);

    ViewportTransform {
        fit_scale,
        effective_scale,
        image_rect,
    }
}

/// Compute fit scale, effective scale (`fit_scale * zoom` when `fit_to_window` else `zoom`),
/// and centered + panned destination rectangle.
pub fn compute_viewport_transform(
    canvas_rect: Rect,
    image_size: [u32; 2],
    zoom: f32,
    pan: [f32; 2],
    fit_to_window: bool,
) -> ViewportTransform {
    compute_viewport_transform_dpi(canvas_rect, image_size, zoom, pan, fit_to_window, 1.0)
}

/// Uploads an RGBA8 image to an `egui::TextureHandle` ONLY when `generation` or `size` changes.
/// Dropping or replacing the handle automatically frees the previous GPU texture in `egui`.
#[derive(Default)]
pub struct GenerationTextureCache {
    cached: Option<(u64, [u32; 2], TextureFilter, TextureHandle)>,
    upload_count: u64,
}

impl GenerationTextureCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upload_count(&self) -> u64 {
        self.upload_count
    }

    pub fn current_generation(&self) -> Option<u64> {
        self.cached.as_ref().map(|(g, _, _, _)| *g)
    }

    pub fn clear(&mut self) {
        self.cached = None;
    }

    pub fn get_or_upload(
        &mut self,
        ctx: &Context,
        texture_name: &str,
        generation: u64,
        size: [u32; 2],
        rgba8: &[u8],
    ) -> &TextureHandle {
        self.get_or_upload_with_filter(
            ctx,
            texture_name,
            generation,
            size,
            rgba8,
            TextureFilter::Linear,
        )
    }

    pub fn get_or_upload_with_filter(
        &mut self,
        ctx: &Context,
        texture_name: &str,
        generation: u64,
        size: [u32; 2],
        rgba8: &[u8],
        filter: TextureFilter,
    ) -> &TextureHandle {
        let needs_upload = !matches!(
            &self.cached,
            Some((g, sz, f, _)) if *g == generation && *sz == size && *f == filter
        );
        if needs_upload {
            let color_image =
                ColorImage::from_rgba_unmultiplied([size[0] as usize, size[1] as usize], rgba8);
            let opts = if filter == TextureFilter::Nearest {
                TextureOptions::NEAREST
            } else {
                OVERVIEW_TEXTURE_OPTIONS
            };
            let handle = ctx.load_texture(texture_name, color_image, opts);
            self.cached = Some((generation, size, filter, handle));
            self.upload_count += 1;
        }
        &self.cached.as_ref().expect("texture uploaded").3
    }

    /// Update magnification filter on `Nearest` (`>= 4x` pixel inspection) vs `Linear` without
    /// discarding generation identity.
    pub fn options_for_scale(effective_pixel_scale: f32) -> TextureOptions {
        let mut opts = OVERVIEW_TEXTURE_OPTIONS;
        if effective_pixel_scale >= 4.0 {
            opts.magnification = TextureFilter::Nearest;
        }
        opts
    }
}

/// Raw RGBA8 pixels returned from `egui`'s real renderer screenshot readback.
#[derive(Debug, Clone)]
pub struct RawScreenshotFrame {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

/// Enqueue a real `ViewportCommand::Screenshot` on `ctx` and wake the event loop.
pub fn request_viewport_screenshot(
    ctx: &Context,
    on_captured: impl FnOnce(RawScreenshotFrame) + Send + 'static,
) {
    let callback = egui::ScreenshotCallback::new(move |image| {
        let width = image.size[0] as u32;
        let height = image.size[1] as u32;
        let mut rgba8 = Vec::with_capacity(image.pixels.len() * 4);
        for px in &image.pixels {
            rgba8.extend_from_slice(&px.to_srgba_unmultiplied());
        }
        on_captured(RawScreenshotFrame {
            width,
            height,
            rgba8,
        });
    });
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
    ctx.request_repaint();
}

/// Toolkit-local semantic widget descriptor recorded during UI layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportSemanticNode {
    pub id: String,
    pub role: String,
    pub label: String,
    pub rect: Option<Rect>,
    pub enabled: bool,
    pub selected: bool,
    pub visible: bool,
    pub value: Option<String>,
}

#[derive(Default, Debug, Clone)]
pub struct SemanticCollector {
    nodes: Vec<ViewportSemanticNode>,
}

impl SemanticCollector {
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    pub fn push(&mut self, node: ViewportSemanticNode) {
        self.nodes.push(node);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_node(
        &mut self,
        id: impl Into<String>,
        role: impl Into<String>,
        label: impl Into<String>,
        rect: Option<Rect>,
        enabled: bool,
        selected: bool,
        value: Option<String>,
    ) {
        self.nodes.push(ViewportSemanticNode {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            rect,
            enabled,
            selected,
            visible: true,
            value,
        });
    }

    /// Record a boolean control (checkbox / toggle) without needing a `Response`.
    pub fn record_checked(
        &mut self,
        id: impl Into<String>,
        role: impl Into<String>,
        label: impl Into<String>,
        checked: bool,
    ) {
        self.nodes.push(ViewportSemanticNode {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            rect: None,
            enabled: true,
            selected: checked,
            visible: true,
            value: Some(checked.to_string()),
        });
    }

    pub fn record_response(
        &mut self,
        id: impl Into<String>,
        role: impl Into<String>,
        label: impl Into<String>,
        response: &egui::Response,
        selected: bool,
        value: Option<String>,
    ) {
        self.nodes.push(ViewportSemanticNode {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            rect: Some(response.rect),
            enabled: response.enabled(),
            selected,
            visible: true,
            value,
        });
    }

    pub fn nodes(&self) -> &[ViewportSemanticNode] {
        &self.nodes
    }
}

/// Paint a backdrop + image texture inside `canvas_rect`, returning the painted rect.
pub fn paint_image_in_canvas(
    painter: &egui::Painter,
    canvas_rect: Rect,
    texture: &TextureHandle,
    image_size: [u32; 2],
    zoom: f32,
    pan: [f32; 2],
    fit_to_window: bool,
) -> ViewportTransform {
    paint_image_in_canvas_with_bg(
        painter,
        canvas_rect,
        texture,
        image_size,
        zoom,
        pan,
        fit_to_window,
        Color32::from_rgb(0x10, 0x12, 0x14),
    )
}

/// Compute visual `[w, h]` after rotating `image_size` by `rotation_quarters * 90°` CW.
pub const fn rotated_visual_size(image_size: [u32; 2], rotation_quarters: u8) -> [u32; 2] {
    if rotation_quarters % 2 == 1 {
        [image_size[1], image_size[0]]
    } else {
        image_size
    }
}

/// Convert clockwise degrees (`0, 90, 180, 270`, or negative) into `0..=3` quarter-turns.
pub const fn rotation_deg_to_quarters(rotation_deg: i16) -> u8 {
    ((rotation_deg.rem_euclid(360)) / 90) as u8
}

/// Draw a texture quad into `dst` clipped to `clip_rect`, flipped (`flip_h`/`flip_v`) and
/// rotated clockwise by `rotation_quarters * 90°` purely in GPU vertex UVs (`0` CPU pixel copies).
#[allow(clippy::too_many_arguments)]
pub fn paint_transformed_texture_rect(
    painter: &egui::Painter,
    clip_rect: Rect,
    tex_id: egui::TextureId,
    dst: Rect,
    uv: Rect,
    flip_h: bool,
    flip_v: bool,
    rotation_quarters: u8,
) {
    let q = rotation_quarters % 4;
    let clipped = painter.with_clip_rect(clip_rect);
    if q == 0 && !flip_h && !flip_v {
        clipped.image(tex_id, dst, uv, Color32::WHITE);
        return;
    }
    let mut c_tl = uv.left_top();
    let mut c_tr = uv.right_top();
    let mut c_br = uv.right_bottom();
    let mut c_bl = uv.left_bottom();
    if flip_h {
        std::mem::swap(&mut c_tl, &mut c_tr);
        std::mem::swap(&mut c_bl, &mut c_br);
    }
    if flip_v {
        std::mem::swap(&mut c_tl, &mut c_bl);
        std::mem::swap(&mut c_tr, &mut c_br);
    }
    let [u_tl, u_tr, u_br, u_bl] = match q {
        1 => [c_bl, c_tl, c_tr, c_br], // 90 deg CW
        2 => [c_br, c_bl, c_tl, c_tr], // 180 deg
        3 => [c_tr, c_br, c_bl, c_tl], // 270 deg CW (90 CCW)
        _ => [c_tl, c_tr, c_br, c_bl],
    };
    let mut mesh = egui::epaint::Mesh::with_texture(tex_id);
    for (pos, v_uv) in [
        (dst.left_top(), u_tl),
        (dst.right_top(), u_tr),
        (dst.right_bottom(), u_br),
        (dst.left_bottom(), u_bl),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: v_uv,
            color: Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    clipped.add(egui::Shape::mesh(mesh));
}

/// Draw a texture quad into `dst` clipped to `clip_rect`, rotated clockwise by
/// `rotation_quarters * 90°` purely in GPU vertex UVs (`0` CPU pixel copies).
pub fn paint_rotated_texture_rect(
    painter: &egui::Painter,
    clip_rect: Rect,
    tex_id: egui::TextureId,
    dst: Rect,
    uv: Rect,
    rotation_quarters: u8,
) {
    paint_transformed_texture_rect(
        painter,
        clip_rect,
        tex_id,
        dst,
        uv,
        false,
        false,
        rotation_quarters,
    );
}

/// Paint a custom `backdrop` + image texture inside `canvas_rect`, computing fit inside `fit_rect`.
#[allow(clippy::too_many_arguments)]
pub fn paint_image_in_canvas_with_bg_fit_rect(
    painter: &egui::Painter,
    canvas_rect: Rect,
    fit_rect: Rect,
    texture: &TextureHandle,
    image_size: [u32; 2],
    zoom: f32,
    pan: [f32; 2],
    fit_to_window: bool,
    pixels_per_point: f32,
    flip_h: bool,
    flip_v: bool,
    rotation_quarters: u8,
    backdrop: Color32,
) -> ViewportTransform {
    painter.rect_filled(canvas_rect, 0.0, backdrop);
    let vis_size = rotated_visual_size(image_size, rotation_quarters);
    let tf = compute_viewport_transform_dpi(
        fit_rect,
        vis_size,
        zoom,
        pan,
        fit_to_window,
        pixels_per_point,
    );
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    paint_transformed_texture_rect(
        painter,
        canvas_rect,
        texture.id(),
        tf.image_rect,
        uv,
        flip_h,
        flip_v,
        rotation_quarters,
    );
    tf
}

/// Paint a custom `backdrop` + image texture inside `canvas_rect`, returning the painted rect.
#[allow(clippy::too_many_arguments)]
pub fn paint_image_in_canvas_with_bg(
    painter: &egui::Painter,
    canvas_rect: Rect,
    texture: &TextureHandle,
    image_size: [u32; 2],
    zoom: f32,
    pan: [f32; 2],
    fit_to_window: bool,
    backdrop: Color32,
) -> ViewportTransform {
    paint_image_in_canvas_with_bg_fit_rect(
        painter,
        canvas_rect,
        canvas_rect,
        texture,
        image_size,
        zoom,
        pan,
        fit_to_window,
        1.0,
        false,
        false,
        0,
        backdrop,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_transform_fits_large_image_and_applies_zoom_and_pan() {
        let canvas = Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(800.0, 600.0));
        let tf_fit = compute_viewport_transform(canvas, [1600, 800], 1.0, [0.0, 0.0], true);
        assert!((tf_fit.fit_scale - 0.5).abs() < 1e-4);
        assert!((tf_fit.image_rect.width() - 800.0).abs() < 1e-3);
        assert!((tf_fit.image_rect.height() - 400.0).abs() < 1e-3);

        let tf_zoomed = compute_viewport_transform(canvas, [1600, 800], 2.0, [15.0, -10.0], true);
        assert!((tf_zoomed.effective_scale - 1.0).abs() < 1e-4);
        assert!((tf_zoomed.image_rect.center().x - (canvas.center().x + 15.0)).abs() < 1e-3);
        assert!((tf_zoomed.image_rect.center().y - (canvas.center().y - 10.0)).abs() < 1e-3);
    }

    #[test]
    fn texture_cache_only_uploads_when_generation_changes_without_window() {
        let ctx = Context::default();
        let mut cache = GenerationTextureCache::new();
        let mut collector = SemanticCollector::new();
        let rgba = [10u8, 200, 30, 255].repeat(4 * 4);

        let mut out1 = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = cache.get_or_upload(ui.ctx(), "viewer-img", 1, [4, 4], &rgba);
            let _ = cache.get_or_upload(ui.ctx(), "viewer-img", 1, [4, 4], &rgba);
            let btn = ui.allocate_response(Vec2::new(60.0, 24.0), egui::Sense::click());
            collector.record_response("btn-next", "button", "Next", &btn, false, None);
        });
        out1.textures_delta.clear();

        assert_eq!(cache.upload_count(), 1);
        assert_eq!(collector.nodes().len(), 1);
        assert_eq!(collector.nodes()[0].id, "btn-next");

        let mut out2 = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = cache.get_or_upload(ui.ctx(), "viewer-img", 2, [4, 4], &rgba);
        });
        out2.textures_delta.clear();
        assert_eq!(cache.upload_count(), 2);

        drop(cache);
        let mut out3 = ctx.run_ui(egui::RawInput::default(), |_| {});
        out3.textures_delta.clear();
    }

    #[test]
    fn startup_window_fit_scales_oversized_and_preserves_small_toolbar_floor() {
        // 1920x1080 display at 1.25x DPI -> 1536x864 logical pt
        let huge = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [6000, 4000],
            monitor_size_pt: [1536.0, 864.0],
            pixels_per_point: 1.25,
            chrome_size_pt: [0.0, 64.0],
            max_screen_fraction: 0.85,
            min_window_pt: [660.0, 440.0],
        });
        assert!(huge.target_window_pt[0] <= 1536.0 * 0.85 + 1.0);
        assert!(huge.target_window_pt[1] <= 864.0 * 0.85 + 1.0);
        assert!(huge.image_fit_scale < 1.0);
        // Canvas matches 3:2 photo aspect cleanly
        let ratio = huge.fit_canvas_pt[0] / huge.fit_canvas_pt[1];
        assert!((ratio - 1.5).abs() < 1e-3);

        // Tiny icon never crushes toolbar below 660x440
        let tiny = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [64, 64],
            monitor_size_pt: [1536.0, 864.0],
            pixels_per_point: 1.25,
            chrome_size_pt: [0.0, 64.0],
            max_screen_fraction: 0.85,
            min_window_pt: [660.0, 440.0],
        });
        assert_eq!(tiny.target_window_pt, [660.0, 440.0]);
        assert!((tiny.image_fit_scale - 1.0).abs() < 1e-5);

        // Portrait and small images honor caller-configured min window bounds (e.g. 380x300 / 460x360)
        // instead of forcing a hidden 480px floor that leaves wide horizontal side gutters.
        let portrait = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [800, 1600],
            monitor_size_pt: [1920.0, 1080.0],
            pixels_per_point: 1.0,
            chrome_size_pt: [0.0, 64.0],
            max_screen_fraction: 0.85,
            min_window_pt: [380.0, 300.0],
        });
        assert_eq!(portrait.target_window_pt, [427.0, 918.0]);

        let small = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [460, 320],
            monitor_size_pt: [1920.0, 1080.0],
            pixels_per_point: 1.0,
            chrome_size_pt: [0.0, 64.0],
            max_screen_fraction: 0.85,
            min_window_pt: [460.0, 360.0],
        });
        assert_eq!(small.target_window_pt, [460.0, 384.0]);
    }

    #[test]
    fn edge_nav_overlap_detects_margins_vs_overflow() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        // Centered portrait image with large left/right margins -> neither edge overlaps
        let portrait = Rect::from_min_size(Pos2::new(300.0, 0.0), Vec2::new(400.0, 600.0));
        assert_eq!(
            compute_edge_nav_overlap(canvas, portrait, EDGE_NAV_ZONE_WIDTH),
            (false, false)
        );
        // Full-width landscape image -> both edges overlap -> auto-hide until hover
        let wide = Rect::from_min_size(Pos2::new(0.0, 100.0), Vec2::new(1000.0, 400.0));
        assert_eq!(
            compute_edge_nav_overlap(canvas, wide, EDGE_NAV_ZONE_WIDTH),
            (true, true)
        );
        // Panned far left so right margin opens up -> left overlaps only
        let panned_left = Rect::from_min_size(Pos2::new(-200.0, 50.0), Vec2::new(800.0, 500.0));
        assert_eq!(
            compute_edge_nav_overlap(canvas, panned_left, EDGE_NAV_ZONE_WIDTH),
            (true, false)
        );
    }

    #[test]
    fn safe_fit_rect_and_top_bottom_overlap_keep_startup_bars_visible() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 664.0));
        let top_zone = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 36.0));
        let bot_zone = Rect::from_min_size(Pos2::new(0.0, 640.0), Vec2::new(1000.0, 24.0));
        let fit_rect = compute_safe_fit_rect(canvas, 38.0, 26.0);
        let tf = compute_viewport_transform(fit_rect, [1000, 600], 1.0, [0.0, 0.0], true);
        assert_eq!(
            compute_top_bottom_bar_overlap(tf.image_rect, top_zone, bot_zone),
            (false, false)
        );

        let zoomed = compute_viewport_transform(fit_rect, [1000, 600], 1.3, [0.0, 0.0], true);
        assert_eq!(
            compute_top_bottom_bar_overlap(zoomed.image_rect, top_zone, bot_zone),
            (true, true)
        );
    }

    #[test]
    fn rotation_quarters_and_visual_dimensions_swap_cleanly() {
        assert_eq!(rotation_deg_to_quarters(-90), 3);
        assert_eq!(rotation_deg_to_quarters(0), 0);
        assert_eq!(rotation_deg_to_quarters(90), 1);
        assert_eq!(rotation_deg_to_quarters(180), 2);
        assert_eq!(rotation_deg_to_quarters(270), 3);
        assert_eq!(rotated_visual_size([1920, 1080], 0), [1920, 1080]);
        assert_eq!(rotated_visual_size([1920, 1080], 1), [1080, 1920]);
        assert_eq!(rotated_visual_size([1920, 1080], 2), [1920, 1080]);
        assert_eq!(rotated_visual_size([1920, 1080], 3), [1080, 1920]);

        // Fit-to-window upscales smaller images cleanly without capping at 1.0, while 1:1 DPI stays 1:1 physical
        let small_fit = compute_viewport_transform_dpi(
            Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
            [200, 100],
            1.0,
            [0.0, 0.0],
            true,
            1.25,
        );
        assert!((small_fit.image_rect.width() - 800.0).abs() < 1e-2);
        let actual_100 = compute_viewport_transform_dpi(
            Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
            [200, 100],
            1.0,
            [0.0, 0.0],
            false,
            1.25,
        );
        assert!((actual_100.image_rect.width() - 160.0).abs() < 1e-2);
    }

    #[test]
    fn viewport_transform_round_trips_coordinates_across_dpi_scales() {
        let canvas = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(1000.0, 700.0));
        for &ppp in &[1.0_f32, 1.25, 1.5, 2.0] {
            for &zoom in &[0.25_f32, 1.0, 4.5] {
                let tf = compute_viewport_transform_dpi(
                    canvas,
                    [1920, 1080],
                    zoom,
                    [35.0, -18.5],
                    false,
                    ppp,
                );
                for &pt in &[
                    Vec2::new(0.0, 0.0),
                    Vec2::new(960.0, 540.0),
                    Vec2::new(1920.0, 1080.0),
                    Vec2::new(-42.5, 1234.25),
                ] {
                    let screen = tf.image_to_screen_pos(pt);
                    let back = tf.screen_to_image_px(screen);
                    assert!(
                        (back.x - pt.x).abs() < 1e-3 && (back.y - pt.y).abs() < 1e-3,
                        "roundtrip failed at ppp={ppp}, zoom={zoom}: {pt:?} -> {screen:?} -> {back:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn scroll_zoom_factor_is_fps_and_event_granularity_invariant() {
        assert_eq!(compute_scroll_zoom_factor(0.0, 1.0), None);
        assert_eq!(compute_scroll_zoom_factor(0.001, 1.0), None);

        let single = compute_scroll_zoom_factor(50.0, 1.0).expect("discrete notch");
        assert!((single - 1.12).abs() < 1e-5);

        // Simulate 10 high-FPS touchpad micro-events summing to the exact same 50.0 delta
        let mut combined_10 = 1.0_f32;
        for _ in 0..10 {
            combined_10 *= compute_scroll_zoom_factor(5.0, 1.0).expect("sub-step");
        }
        assert!(
            (combined_10 - single).abs() < 1e-5,
            "10-step cumulative {combined_10} != single {single}"
        );

        // Opposite direction cancels back to 1.0
        let down = compute_scroll_zoom_factor(-50.0, 1.0).expect("zoom out");
        assert!((single * down - 1.0).abs() < 1e-5);

        // Pinch-to-zoom works independently of wheel scroll
        let pinch = compute_scroll_zoom_factor(0.0, 1.25).expect("pinch");
        assert!((pinch - 1.25).abs() < 1e-5);
    }
}
