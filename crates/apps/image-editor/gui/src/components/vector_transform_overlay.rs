//! Interactive canvas input & crisp `egui::Painter` overlays for:
//! - Free Transform (`Ctrl+T`: Scale, Rotate, Skew, Distort, Perspective)
//! - Shape Tools (`U`: Rectangle, Ellipse, Polygon, Star, Line)
//! - Pen / Bézier Tool (`P`: Corner/Smooth/Cusp anchors + rubber-band preview)
//! - Path / Direct Select Tool (`A`: drag vector anchors, Bézier handles, and items)

use comp_egui_viewport::ViewportTransform;
use editor_core::{
    SharedDocumentStore, flatten_path_commands, geometry_to_subpaths, vector_item_bounds,
};
use editor_protocol::{
    DocumentSummary, EditorCommand, EditorState, EditorTool, IDENTITY_AFFINE_2D, LayerId,
    LayerKind, VectorFillRule, VectorGeometry, VectorItem, VectorItemId, VectorPathCommand,
    VectorStrokeStyle,
};
use egui::{Color32, CornerRadius, CursorIcon, Key, Pos2, Rect, Stroke, Ui, Vec2};

use super::{
    EditorUiIntent, PenAnchor, PenDraftState, ShapeKind, ShapeOutputMode, ShapeToolOptions,
    TransformHandle, TransformMode, TransformSession,
};

#[derive(Debug, Clone)]
pub struct ShapeDragState {
    pub start_px: [f32; 2],
    pub current_px: [f32; 2],
    pub space_last_px: Option<[f32; 2]>,
}

#[derive(Debug, Clone)]
pub enum PathDragKind {
    /// Translating the whole item by modifying `transform[4..6]`.
    TranslateItem { orig_tx: f64, orig_ty: f64 },
    /// Dragging one of 8 bounding-box resize handles (`0..4` corners TL/TR/BR/BL, `4..8` edges T/R/B/L).
    ResizeHandle {
        handle_idx: u8,
        orig_bounds: [f32; 4],
    },
    /// Dragging the live Corner Radius handle inside the top-left corner of a `Rect`.
    RectCornerRadius,
    /// Dragging the live Inner Ratio handle on a `Star` inner vertex.
    StarInnerRatio,
    /// Dragging the outer apex handle of a `Polygon` or `Star` (updates radius & rotation).
    PolygonRadiusRotate,
    /// Dragging endpoint 0 `(x1, y1)` or endpoint 1 `(x2, y2)` of a `Line`.
    LineEndpoint { end_idx: u8 },
    /// Dragging a specific point inside `VectorGeometry::Path { commands, .. }`.
    /// `slot`: 0 = endpoint `(x, y)`, 1 = `cx1, cy1`, 2 = `cx2, cy2`.
    PathControlPoint { cmd_idx: usize, slot: u8 },
}

/// Shared `egui::Id` synchronizing the selected [`VectorItemId`] between the canvas and
/// the right-sidebar `Shape Properties` Inspector.
pub fn selected_vector_item_id_key() -> egui::Id {
    egui::Id::unique("editor_vector_inspector_item_id")
}

#[derive(Debug, Clone)]
pub struct PathSelectDragState {
    pub layer_id: LayerId,
    pub base_item: VectorItem,
    pub kind: PathDragKind,
    pub start_px: [f32; 2],
    pub gesture_id: String,
}

#[derive(Debug, Default)]
pub struct VectorCanvasState {
    pub shape_drag: Option<ShapeDragState>,
    pub path_drag: Option<PathSelectDragState>,
}

#[inline]
fn doc_to_screen(tf: &ViewportTransform, x: f32, y: f32) -> Pos2 {
    Pos2::new(
        tf.image_rect.left() + x * tf.effective_scale,
        tf.image_rect.top() + y * tf.effective_scale,
    )
}

#[inline]
fn screen_to_doc(tf: &ViewportTransform, p: Pos2) -> [f32; 2] {
    [
        (p.x - tf.image_rect.left()) / tf.effective_scale.max(1e-5),
        (p.y - tf.image_rect.top()) / tf.effective_scale.max(1e-5),
    ]
}

/// Builds a [`VectorItem`] from the current shape drag box + options.
pub fn build_shape_vector_item(
    start: [f32; 2],
    cur: [f32; 2],
    opts: &ShapeToolOptions,
    fg_color: [u8; 4],
    bg_color: [u8; 4],
    shift_down: bool,
    alt_down: bool,
) -> VectorItem {
    let mut dx = cur[0] - start[0];
    let mut dy = cur[1] - start[1];

    let geometry = match opts.kind {
        ShapeKind::Line => {
            if shift_down {
                let ang = dy.atan2(dx);
                let snapped =
                    (ang / (std::f32::consts::FRAC_PI_4)).round() * std::f32::consts::FRAC_PI_4;
                let len = dx.hypot(dy);
                dx = len * snapped.cos();
                dy = len * snapped.sin();
            }
            let (x0, y0, x1, y1) = if alt_down {
                (start[0] - dx, start[1] - dy, start[0] + dx, start[1] + dy)
            } else {
                (start[0], start[1], start[0] + dx, start[1] + dy)
            };
            VectorGeometry::Line {
                x0,
                y0,
                x1,
                y1,
                arrow_start: opts.arrow_start,
                arrow_end: opts.arrow_end,
            }
        }
        ShapeKind::Rect | ShapeKind::Ellipse | ShapeKind::Polygon | ShapeKind::Star => {
            if shift_down || matches!(opts.kind, ShapeKind::Polygon | ShapeKind::Star) {
                let side = dx.abs().max(dy.abs());
                dx = if dx < 0.0 { -side } else { side };
                dy = if dy < 0.0 { -side } else { side };
            }
            let (x0, y0, x1, y1) = if alt_down {
                (
                    start[0] - dx.abs(),
                    start[1] - dy.abs(),
                    start[0] + dx.abs(),
                    start[1] + dy.abs(),
                )
            } else {
                (
                    start[0].min(start[0] + dx),
                    start[1].min(start[1] + dy),
                    start[0].max(start[0] + dx),
                    start[1].max(start[1] + dy),
                )
            };
            let w = (x1 - x0).max(1.0);
            let h = (y1 - y0).max(1.0);
            match opts.kind {
                ShapeKind::Rect => VectorGeometry::Rect {
                    x: x0,
                    y: y0,
                    width: w,
                    height: h,
                    corner_radius: opts.corner_radius,
                },
                ShapeKind::Ellipse => VectorGeometry::Ellipse {
                    cx: (x0 + x1) * 0.5,
                    cy: (y0 + y1) * 0.5,
                    rx: w * 0.5,
                    ry: h * 0.5,
                },
                ShapeKind::Polygon => VectorGeometry::Polygon {
                    cx: (x0 + x1) * 0.5,
                    cy: (y0 + y1) * 0.5,
                    radius: w.min(h) * 0.5,
                    sides: opts.polygon_sides.clamp(3, 64),
                    star: false,
                    inner_radius_ratio: opts.star_inner_ratio,
                    rotation_deg: 0.0,
                },
                ShapeKind::Star => VectorGeometry::Polygon {
                    cx: (x0 + x1) * 0.5,
                    cy: (y0 + y1) * 0.5,
                    radius: w.min(h) * 0.5,
                    sides: opts.polygon_sides.clamp(3, 64),
                    star: true,
                    inner_radius_ratio: opts.star_inner_ratio,
                    rotation_deg: 0.0,
                },
                ShapeKind::Line => unreachable!(),
            }
        }
    };

    let fill_rgba = if opts.kind == ShapeKind::Line {
        if opts.arrow_start || opts.arrow_end {
            Some(bg_color)
        } else {
            None
        }
    } else if opts.fill_enabled {
        Some(fg_color)
    } else {
        None
    };

    let stroke = if opts.stroke_enabled || opts.kind == ShapeKind::Line {
        Some(VectorStrokeStyle {
            rgba: if opts.kind == ShapeKind::Line && !opts.stroke_enabled {
                fg_color
            } else {
                bg_color
            },
            width_px: opts.stroke_width_px.max(0.5),
            ..Default::default()
        })
    } else {
        None
    };

    VectorItem {
        id: VectorItemId(0),
        geometry,
        fill_rgba,
        fill_rule: VectorFillRule::NonZero,
        stroke,
        transform: IDENTITY_AFFINE_2D,
    }
}

/// Builds a [`VectorItem`] from the current [`PenDraftState`].
pub fn build_pen_vector_item(
    pen: &PenDraftState,
    opts: &ShapeToolOptions,
    fg_color: [u8; 4],
    bg_color: [u8; 4],
) -> VectorItem {
    let commands = pen.to_path_commands();
    let fill_rgba = if opts.fill_enabled && (pen.closed || pen.anchors.len() >= 3) {
        Some(fg_color)
    } else {
        None
    };
    let stroke = if opts.stroke_enabled || fill_rgba.is_none() {
        Some(VectorStrokeStyle {
            rgba: if opts.stroke_enabled {
                bg_color
            } else {
                fg_color
            },
            width_px: opts.stroke_width_px.max(0.5),
            ..Default::default()
        })
    } else {
        None
    };
    VectorItem {
        id: VectorItemId(0),
        geometry: VectorGeometry::Path {
            commands,
            closed: pen.closed,
        },
        fill_rgba,
        fill_rule: VectorFillRule::NonZero,
        stroke,
        transform: IDENTITY_AFFINE_2D,
    }
}

fn point_in_quad(p: [f64; 2], q: [[f64; 2]; 4]) -> bool {
    let mut pos = 0;
    let mut neg = 0;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross > 0.0 {
            pos += 1;
        } else if cross < 0.0 {
            neg += 1;
        }
    }
    pos == 0 || neg == 0
}

fn hit_test_transform_handle(
    tf: &ViewportTransform,
    sess: &TransformSession,
    pointer: Pos2,
) -> TransformHandle {
    let quad = sess.current_quad();
    let sc: [Pos2; 4] = [
        doc_to_screen(tf, quad[0][0] as f32, quad[0][1] as f32),
        doc_to_screen(tf, quad[1][0] as f32, quad[1][1] as f32),
        doc_to_screen(tf, quad[2][0] as f32, quad[2][1] as f32),
        doc_to_screen(tf, quad[3][0] as f32, quad[3][1] as f32),
    ];

    // Pivot hit
    let pivot_doc = [
        sess.pivot[0] + sess.translate[0],
        sess.pivot[1] + sess.translate[1],
    ];
    let pivot_sc = doc_to_screen(tf, pivot_doc[0] as f32, pivot_doc[1] as f32);
    if pointer.distance(pivot_sc) <= 9.0 {
        return TransformHandle::Pivot;
    }

    // Corner handles
    for (i, &c) in sc.iter().enumerate() {
        if pointer.distance(c) <= 10.0 {
            return TransformHandle::Corner(i);
        }
    }

    // Edge midpoint handles
    for e in 0..4 {
        let mid = Pos2::new(
            (sc[e].x + sc[(e + 1) % 4].x) * 0.5,
            (sc[e].y + sc[(e + 1) % 4].y) * 0.5,
        );
        if pointer.distance(mid) <= 9.0 {
            return TransformHandle::Edge(e);
        }
    }

    let doc_p = screen_to_doc(tf, pointer);
    if point_in_quad([f64::from(doc_p[0]), f64::from(doc_p[1])], quad) {
        TransformHandle::Move
    } else {
        TransformHandle::Rotate
    }
}

/// Handles canvas input for Free Transform, Shape, Pen, and PathSelect tools.
/// Returns `true` if the active session/tool consumed pointer input.
#[allow(clippy::too_many_arguments)]
pub fn handle_vector_and_transform_input(
    ui: &Ui,
    resp: &egui::Response,
    canvas_area: Rect,
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: &ViewportTransform,
    space_down: bool,
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
    has_modal: bool,
    guide_dragging: bool,
    shape_opts: &ShapeToolOptions,
    pen_draft: &mut PenDraftState,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    next_gesture_seq: &mut u64,
    intents: &mut Vec<EditorUiIntent>,
) -> bool {
    if has_modal || guide_dragging || (space_down && vector_canvas.shape_drag.is_none()) {
        return false;
    }

    let hover_pos = ui.input(|i| {
        i.pointer
            .interact_pos()
            .or_else(|| i.pointer.hover_pos())
            .or_else(|| i.pointer.latest_pos())
    });
    let canvas_pointer_active = resp.hovered() || resp.is_pointer_button_down_on();
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_released = ui.input(|i| i.pointer.primary_released());

    // 1. Active Free Transform Session (`Ctrl+T`) takes top priority
    if let Some(sess) = transform_session.as_mut() {
        if sess.doc_id != doc.id {
            *transform_session = None;
            return false;
        }
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            intents.push(EditorUiIntent::CommitTransformRequested);
            return true;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            intents.push(EditorUiIntent::CancelTransformRequested);
            return true;
        }

        if let Some(pos) = hover_pos
            && canvas_area.contains(pos)
        {
            let h = sess
                .active_handle
                .unwrap_or_else(|| hit_test_transform_handle(tf, sess, pos));
            let cursor = match h {
                TransformHandle::Move | TransformHandle::Pivot => CursorIcon::Move,
                TransformHandle::Rotate => CursorIcon::Alias,
                TransformHandle::Corner(0 | 2) => CursorIcon::ResizeNwSe,
                TransformHandle::Corner(1 | 3) => CursorIcon::ResizeNeSw,
                TransformHandle::Edge(0 | 2) => CursorIcon::ResizeVertical,
                TransformHandle::Edge(1 | 3) => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::Default,
            };
            ui.ctx().set_cursor_icon(cursor);

            if primary_pressed && resp.hovered() {
                let doc_p = screen_to_doc(tf, pos);
                sess.active_handle = Some(hit_test_transform_handle(tf, sess, pos));
                sess.drag_start_px = [f64::from(doc_p[0]), f64::from(doc_p[1])];
                sess.drag_start_translate = sess.translate;
                sess.drag_start_scale = sess.scale;
                sess.drag_start_angle_deg = sess.angle_deg;
                sess.drag_start_skew_deg = sess.skew_deg;
                sess.drag_start_quad = sess.current_quad();
                sess.drag_start_pivot = sess.pivot;
            }
        }

        if primary_down
            && let Some(handle) = sess.active_handle
            && let Some(pos) = hover_pos
        {
            let doc_p = screen_to_doc(tf, pos);
            let cur = [f64::from(doc_p[0]), f64::from(doc_p[1])];
            let dx = cur[0] - sess.drag_start_px[0];
            let dy = cur[1] - sess.drag_start_px[1];
            let src_w = (sess.src_rect[2] - sess.src_rect[0]).max(1.0);
            let src_h = (sess.src_rect[3] - sess.src_rect[1]).max(1.0);

            match handle {
                TransformHandle::Pivot => {
                    sess.pivot = [sess.drag_start_pivot[0] + dx, sess.drag_start_pivot[1] + dy];
                }
                TransformHandle::Move => {
                    if sess.use_homography {
                        for i in 0..4 {
                            sess.dst_quad[i] = [
                                sess.drag_start_quad[i][0] + dx,
                                sess.drag_start_quad[i][1] + dy,
                            ];
                        }
                    } else {
                        sess.translate = [
                            sess.drag_start_translate[0] + dx,
                            sess.drag_start_translate[1] + dy,
                        ];
                        sess.sync_quad_from_affine();
                    }
                }
                TransformHandle::Rotate => {
                    let cx = sess.pivot[0] + sess.translate[0];
                    let cy = sess.pivot[1] + sess.translate[1];
                    let a0 = (sess.drag_start_px[1] - cy).atan2(sess.drag_start_px[0] - cx);
                    let a1 = (cur[1] - cy).atan2(cur[0] - cx);
                    let mut deg = sess.drag_start_angle_deg + (a1 - a0).to_degrees();
                    if shift_down {
                        deg = (deg / 15.0).round() * 15.0;
                    }
                    sess.angle_deg = deg;
                    sess.use_homography = false;
                    sess.sync_quad_from_affine();
                }
                TransformHandle::Corner(ci) => {
                    let perspective = sess.mode == TransformMode::Perspective
                        || (ctrl_down && alt_down && shift_down);
                    let distort =
                        sess.mode == TransformMode::Distort || sess.use_homography || ctrl_down;
                    if perspective || distort {
                        sess.use_homography = true;
                        let mut q = sess.drag_start_quad;
                        q[ci] = [q[ci][0] + dx, q[ci][1] + dy];
                        if perspective {
                            // Mirror opposite horizontal/vertical partner on dominant drag axis
                            let partner = if dx.abs() >= dy.abs() {
                                match ci {
                                    0 => 1,
                                    1 => 0,
                                    2 => 3,
                                    _ => 2,
                                }
                            } else {
                                match ci {
                                    0 => 3,
                                    3 => 0,
                                    1 => 2,
                                    _ => 1,
                                }
                            };
                            if dx.abs() >= dy.abs() {
                                q[partner][0] -= dx;
                            } else {
                                q[partner][1] -= dy;
                            }
                        }
                        if editor_core::is_convex_quad(q) {
                            sess.dst_quad = q;
                        }
                    } else {
                        let sign_x = if ci == 1 || ci == 2 { 1.0 } else { -1.0 };
                        let sign_y = if ci == 2 || ci == 3 { 1.0 } else { -1.0 };
                        let factor = if alt_down { 2.0 } else { 1.0 };
                        let mut sx =
                            (sess.drag_start_scale[0] + (sign_x * dx * factor) / src_w).max(0.02);
                        let mut sy =
                            (sess.drag_start_scale[1] + (sign_y * dy * factor) / src_h).max(0.02);
                        if shift_down {
                            let avg = ((sx / sess.drag_start_scale[0])
                                + (sy / sess.drag_start_scale[1]))
                                * 0.5;
                            sx = (sess.drag_start_scale[0] * avg).max(0.02);
                            sy = (sess.drag_start_scale[1] * avg).max(0.02);
                        }
                        sess.scale = [sx, sy];
                        sess.sync_quad_from_affine();
                    }
                }
                TransformHandle::Edge(ei) => {
                    let skew = sess.mode == TransformMode::Skew || (ctrl_down && shift_down);
                    if skew {
                        sess.use_homography = false;
                        match ei {
                            0 | 2 => {
                                let sign = if ei == 0 { -1.0 } else { 1.0 };
                                sess.skew_deg[0] = (sess.drag_start_skew_deg[0]
                                    + (sign * dx / src_h).atan().to_degrees())
                                .clamp(-75.0, 75.0);
                            }
                            _ => {
                                let sign = if ei == 3 { -1.0 } else { 1.0 };
                                sess.skew_deg[1] = (sess.drag_start_skew_deg[1]
                                    + (sign * dy / src_w).atan().to_degrees())
                                .clamp(-75.0, 75.0);
                            }
                        }
                        sess.sync_quad_from_affine();
                    } else {
                        let factor = if alt_down { 2.0 } else { 1.0 };
                        match ei {
                            0 => {
                                sess.scale[1] =
                                    (sess.drag_start_scale[1] - (dy * factor) / src_h).max(0.02);
                            }
                            2 => {
                                sess.scale[1] =
                                    (sess.drag_start_scale[1] + (dy * factor) / src_h).max(0.02);
                            }
                            3 => {
                                sess.scale[0] =
                                    (sess.drag_start_scale[0] - (dx * factor) / src_w).max(0.02);
                            }
                            _ => {
                                sess.scale[0] =
                                    (sess.drag_start_scale[0] + (dx * factor) / src_w).max(0.02);
                            }
                        }
                        sess.sync_quad_from_affine();
                    }
                }
            }
        }
        if primary_released {
            sess.active_handle = None;
        }
        return true;
    }

    // 2. Shape Tool (`U`)
    if state.active_tool == EditorTool::Shape {
        if let Some(pos) = hover_pos
            && canvas_area.contains(pos)
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if primary_pressed && canvas_pointer_active {
                let p = screen_to_doc(tf, pos);
                vector_canvas.shape_drag = Some(ShapeDragState {
                    start_px: p,
                    current_px: p,
                    space_last_px: None,
                });
            }
        }
        if let Some(drag) = vector_canvas.shape_drag.as_mut() {
            if let Some(pos) = hover_pos {
                let p = screen_to_doc(tf, pos);
                if space_down {
                    if let Some(prev) = drag.space_last_px {
                        let ddx = p[0] - prev[0];
                        let ddy = p[1] - prev[1];
                        drag.start_px[0] += ddx;
                        drag.start_px[1] += ddy;
                        drag.current_px[0] += ddx;
                        drag.current_px[1] += ddy;
                    }
                    drag.space_last_px = Some(p);
                } else {
                    drag.space_last_px = None;
                    drag.current_px = p;
                }
            }
            if primary_released || !primary_down {
                let finished = vector_canvas.shape_drag.take().unwrap();
                let dist = (finished.current_px[0] - finished.start_px[0])
                    .hypot(finished.current_px[1] - finished.start_px[1]);
                if dist >= 2.0 {
                    let item = build_shape_vector_item(
                        finished.start_px,
                        finished.current_px,
                        shape_opts,
                        state.fg_color,
                        state.bg_color,
                        shift_down,
                        alt_down,
                    );
                    match shape_opts.output_mode {
                        ShapeOutputMode::Shape => {
                            intents.push(EditorUiIntent::Command(EditorCommand::AddVectorItem {
                                layer_id: None,
                                item,
                                force_new_layer: shape_opts.new_layer_per_shape,
                            }));
                        }
                        ShapeOutputMode::Pixels => {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::RasterizeShapeToLayer { item },
                            ));
                        }
                        ShapeOutputMode::Path => {
                            let sps = geometry_to_subpaths(&item.geometry, item.transform, 1.0);
                            if let Some(sp) = sps.first() {
                                pen_draft.clear();
                                pen_draft.anchors = sp
                                    .points
                                    .iter()
                                    .map(|&[x, y]| PenAnchor {
                                        pos: [x as f32, y as f32],
                                        handle_in: None,
                                        handle_out: None,
                                    })
                                    .collect();
                                pen_draft.closed = sp.closed;
                            }
                        }
                    }
                }
            }
        }
        return true;
    } else {
        vector_canvas.shape_drag = None;
    }

    // 3. Pen / Bézier Tool (`P`)
    if state.active_tool == EditorTool::Pen {
        if ui.input(|i| i.key_pressed(Key::Enter)) && pen_draft.anchors.len() >= 2 {
            intents.push(EditorUiIntent::PenCommitRequested);
            return true;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) && pen_draft.is_active() {
            intents.push(EditorUiIntent::PenClearRequested);
            return true;
        }
        if ui.input(|i| i.key_pressed(Key::Backspace)) && !pen_draft.anchors.is_empty() {
            if pen_draft.closed {
                pen_draft.closed = false;
            } else {
                pen_draft.anchors.pop();
            }
            return true;
        }

        if let Some(pos) = hover_pos
            && canvas_area.contains(pos)
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            let doc_p = screen_to_doc(tf, pos);
            pen_draft.cursor_px = Some(doc_p);

            if primary_pressed && canvas_pointer_active {
                if pen_draft.closed {
                    // Start a fresh path if previous one was closed
                    pen_draft.clear();
                }
                let close_hit = pen_draft.anchors.len() >= 3
                    && doc_to_screen(tf, pen_draft.anchors[0].pos[0], pen_draft.anchors[0].pos[1])
                        .distance(pos)
                        <= 10.0;
                if close_hit {
                    pen_draft.closed = true;
                    pen_draft.dragging_handle = true;
                } else {
                    pen_draft.anchors.push(PenAnchor {
                        pos: doc_p,
                        handle_in: None,
                        handle_out: None,
                    });
                    pen_draft.dragging_handle = true;
                }
            }

            if primary_down && pen_draft.dragging_handle {
                let target_idx = if pen_draft.closed {
                    0
                } else {
                    pen_draft.anchors.len().saturating_sub(1)
                };
                if let Some(anchor) = pen_draft.anchors.get_mut(target_idx) {
                    let dist = (doc_p[0] - anchor.pos[0]).hypot(doc_p[1] - anchor.pos[1]);
                    if dist * tf.effective_scale >= 3.0 {
                        anchor.handle_out = Some(doc_p);
                        if !alt_down {
                            anchor.handle_in = Some([
                                2.0 * anchor.pos[0] - doc_p[0],
                                2.0 * anchor.pos[1] - doc_p[1],
                            ]);
                        }
                    }
                }
            }
        }
        if primary_released || !primary_down {
            pen_draft.dragging_handle = false;
        }
        return true;
    }

    // 4. Vector item editing: `Move (V)` = object/whole-shape, `PathSelect (A)` = nodes.
    if matches!(state.active_tool, EditorTool::Move | EditorTool::PathSelect) {
        let mode = if state.active_tool == EditorTool::Move {
            VectorEditMode::Object
        } else {
            VectorEditMode::Node
        };
        return handle_vector_item_edit(
            ui,
            resp,
            canvas_area,
            doc,
            doc_store,
            tf,
            ctrl_down,
            shift_down,
            alt_down,
            has_modal,
            guide_dragging,
            vector_canvas,
            next_gesture_seq,
            intents,
            mode,
        );
    }

    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VectorEditMode {
    Object,
    Node,
}

struct ActiveVectorItems {
    layer_id: LayerId,
    off_x: f32,
    off_y: f32,
    items: Vec<VectorItem>,
}

fn active_vector_layer_items(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
) -> Option<ActiveVectorItems> {
    let layer_sum = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid))
        .filter(|l| l.kind == LayerKind::Vector && !l.locked)?;
    let items = doc_store
        .read()
        .ok()?
        .get(doc.id)
        .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer_sum.id))
        .and_then(|l| l.vector_data())
        .map(|v| v.items.clone())
        .unwrap_or_default();
    Some(ActiveVectorItems {
        layer_id: layer_sum.id,
        off_x: layer_sum.offset_x as f32,
        off_y: layer_sum.offset_y as f32,
        items,
    })
}

fn selected_vector_item<'a>(items: &'a [VectorItem], ui: &Ui) -> Option<&'a VectorItem> {
    let id: Option<VectorItemId> = ui.ctx().data(|d| d.get_temp(selected_vector_item_id_key()));
    id.and_then(|id| items.iter().find(|it| it.id == id))
        .or_else(|| items.last())
}

fn hit_test_item_body(item: &VectorItem, off_x: f32, off_y: f32, doc_p: [f32; 2]) -> bool {
    vector_item_bounds(item).is_some_and(|[x0, y0, x1, y1]| {
        let lx = doc_p[0] - off_x;
        let ly = doc_p[1] - off_y;
        lx >= x0 - 6.0 && lx <= x1 + 6.0 && ly >= y0 - 6.0 && ly <= y1 + 6.0
    })
}

fn drag_cursor(kind: &PathDragKind) -> CursorIcon {
    match kind {
        PathDragKind::ResizeHandle { handle_idx, .. } => match handle_idx {
            0 | 2 => CursorIcon::ResizeNwSe,
            1 | 3 => CursorIcon::ResizeNeSw,
            4 | 6 => CursorIcon::ResizeVertical,
            _ => CursorIcon::ResizeHorizontal,
        },
        PathDragKind::LineEndpoint { .. }
        | PathDragKind::RectCornerRadius
        | PathDragKind::StarInnerRatio
        | PathDragKind::PolygonRadiusRotate
        | PathDragKind::PathControlPoint { .. } => CursorIcon::Grab,
        PathDragKind::TranslateItem { .. } => CursorIcon::Move,
    }
}

/// Hit-test used by the canvas Move layer-drag gate. Returns `true` when the pointer is over an
/// existing vector item (body or smart/resize handle) so object-select can take precedence.
pub fn vector_object_hit_test(
    ui: &Ui,
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: &ViewportTransform,
    pos: Pos2,
) -> bool {
    if state.active_tool != EditorTool::Move {
        return false;
    }
    let Some(active) = active_vector_layer_items(doc, doc_store) else {
        return false;
    };
    let doc_p = screen_to_doc(tf, pos);
    let smart_handle = selected_vector_item(&active.items, ui).is_some_and(|sel| {
        hit_test_parametric_handles(sel, active.off_x, active.off_y, tf, pos).is_some()
    });
    smart_handle
        || active
            .items
            .iter()
            .rev()
            .any(|item| hit_test_item_body(item, active.off_x, active.off_y, doc_p))
}

#[allow(clippy::too_many_arguments)]
fn handle_vector_item_edit(
    ui: &Ui,
    resp: &egui::Response,
    canvas_area: Rect,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: &ViewportTransform,
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
    has_modal: bool,
    guide_dragging: bool,
    vector_canvas: &mut VectorCanvasState,
    next_gesture_seq: &mut u64,
    intents: &mut Vec<EditorUiIntent>,
    mode: VectorEditMode,
) -> bool {
    if has_modal || guide_dragging {
        return false;
    }
    let Some(active) = active_vector_layer_items(doc, doc_store) else {
        vector_canvas.path_drag = None;
        return false;
    };
    let sel_key = selected_vector_item_id_key();
    let selected_item = selected_vector_item(&active.items, ui).cloned();

    if !ui.ctx().egui_wants_keyboard_input()
        && mode == VectorEditMode::Node
        && ui.input(|i| i.key_pressed(Key::Escape))
    {
        intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
            tool: EditorTool::Move,
        }));
        return true;
    }

    if !ui.ctx().egui_wants_keyboard_input()
        && let Some(sel) = selected_item.as_ref()
    {
        if ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
            intents.push(EditorUiIntent::Command(EditorCommand::DeleteVectorItem {
                layer_id: active.layer_id,
                item_id: sel.id,
            }));
            return true;
        }
        if let VectorGeometry::Polygon { sides, .. } = sel.geometry {
            let delta = if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                1i32
            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                -1i32
            } else {
                0
            };
            if delta != 0 {
                let mut updated = sel.clone();
                if let VectorGeometry::Polygon {
                    sides: ref mut s, ..
                } = updated.geometry
                {
                    *s = (sides as i32 + delta).clamp(3, 24) as u32;
                }
                intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
                    layer_id: active.layer_id,
                    item: updated,
                    gesture_id: Some(format!("vec-sides-{}", sel.id.0)),
                }));
                return true;
            }
        }
    }

    let hover_pos = ui.input(|i| {
        i.pointer
            .interact_pos()
            .or_else(|| i.pointer.hover_pos())
            .or_else(|| i.pointer.latest_pos())
    });
    let canvas_pointer_active = resp.hovered() || resp.is_pointer_button_down_on();
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_released = ui.input(|i| i.pointer.primary_released());

    if let Some(pos) = hover_pos
        && canvas_area.contains(pos)
        && canvas_pointer_active
    {
        ui.ctx().set_cursor_icon(CursorIcon::Default);
        let doc_p = screen_to_doc(tf, pos);

        // Double-click on an object selects it and jumps into node editing.
        if mode == VectorEditMode::Object
            && resp.double_clicked()
            && let Some(hit) = active
                .items
                .iter()
                .rev()
                .find(|item| hit_test_item_body(item, active.off_x, active.off_y, doc_p))
        {
            ui.ctx().data_mut(|d| d.insert_temp(sel_key, hit.id));
            intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                tool: EditorTool::PathSelect,
            }));
            return true;
        }

        if primary_pressed {
            let mut hit: Option<(VectorItem, PathDragKind)> = None;

            if mode == VectorEditMode::Object {
                // Object Select: smart handles and 8 bbox handles first, then whole item body.
                if let Some(sel) = selected_item.as_ref() {
                    hit = hit_test_parametric_handles(sel, active.off_x, active.off_y, tf, pos);
                }
                if hit.is_none() {
                    for item in active.items.iter().rev() {
                        if hit_test_item_body(item, active.off_x, active.off_y, doc_p) {
                            hit = Some((
                                item.clone(),
                                PathDragKind::TranslateItem {
                                    orig_tx: item.transform[4],
                                    orig_ty: item.transform[5],
                                },
                            ));
                            break;
                        }
                    }
                }
            } else {
                // Node Select: Bézier controls first; Shift+Click inserts anchors. Parametric
                // shape bodies can be focused but are not dragged here (use Object Select).
                'outer: for item in active.items.iter().rev() {
                    if let VectorGeometry::Path { commands, .. } = &item.geometry {
                        for (ci, cmd) in commands.iter().enumerate() {
                            let pts: Vec<(u8, [f32; 2])> = match *cmd {
                                VectorPathCommand::MoveTo { x, y }
                                | VectorPathCommand::LineTo { x, y } => vec![(0, [x, y])],
                                VectorPathCommand::CubicTo {
                                    cx1,
                                    cy1,
                                    cx2,
                                    cy2,
                                    x,
                                    y,
                                } => vec![(0, [x, y]), (1, [cx1, cy1]), (2, [cx2, cy2])],
                                VectorPathCommand::Close => Vec::new(),
                            };
                            for (slot, lp) in pts {
                                let tp = editor_core::apply_affine_point(
                                    item.transform,
                                    [f64::from(lp[0]), f64::from(lp[1])],
                                );
                                let sp = doc_to_screen(
                                    tf,
                                    tp[0] as f32 + active.off_x,
                                    tp[1] as f32 + active.off_y,
                                );
                                if pos.distance(sp) <= 9.0 {
                                    if alt_down && slot == 0 && ci > 0 {
                                        let mut toggled = item.clone();
                                        if toggle_path_anchor_smooth(&mut toggled, ci) {
                                            ui.ctx().data_mut(|d| {
                                                d.insert_temp(sel_key, toggled.id);
                                            });
                                            intents.push(EditorUiIntent::Command(
                                                EditorCommand::UpdateVectorItem {
                                                    layer_id: active.layer_id,
                                                    item: toggled,
                                                    gesture_id: None,
                                                },
                                            ));
                                            return true;
                                        }
                                    }
                                    hit = Some((
                                        item.clone(),
                                        PathDragKind::PathControlPoint { cmd_idx: ci, slot },
                                    ));
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
                if hit.is_none() && shift_down {
                    for item in active.items.iter().rev() {
                        if let Some(inserted) =
                            try_insert_path_anchor_at(item, active.off_x, active.off_y, tf, pos)
                        {
                            ui.ctx().data_mut(|d| d.insert_temp(sel_key, inserted.id));
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::UpdateVectorItem {
                                    layer_id: active.layer_id,
                                    item: inserted,
                                    gesture_id: None,
                                },
                            ));
                            return true;
                        }
                    }
                }
                if hit.is_none() {
                    for item in active.items.iter().rev() {
                        if hit_test_item_body(item, active.off_x, active.off_y, doc_p) {
                            ui.ctx().data_mut(|d| d.insert_temp(sel_key, item.id));
                            break;
                        }
                    }
                }
            }

            if let Some((base_item, kind)) = hit {
                ui.ctx().set_cursor_icon(drag_cursor(&kind));
                ui.ctx().data_mut(|d| d.insert_temp(sel_key, base_item.id));
                *next_gesture_seq = next_gesture_seq.saturating_add(1);
                vector_canvas.path_drag = Some(PathSelectDragState {
                    layer_id: active.layer_id,
                    base_item,
                    kind,
                    start_px: doc_p,
                    gesture_id: format!("vec-edit-{}", *next_gesture_seq),
                });
            }
        } else if let Some(sel) = selected_item.as_ref() {
            if mode == VectorEditMode::Object
                && let Some(kind) =
                    hit_test_parametric_handles(sel, active.off_x, active.off_y, tf, pos)
            {
                ui.ctx().set_cursor_icon(drag_cursor(&kind.1));
            } else if hit_test_item_body(sel, active.off_x, active.off_y, doc_p) {
                ui.ctx().set_cursor_icon(CursorIcon::Move);
            }
        }
    }

    if primary_down
        && let Some(drag) = vector_canvas.path_drag.as_ref()
        && let Some(pos) = hover_pos
    {
        let doc_p = screen_to_doc(tf, pos);
        let updated = apply_path_select_drag(
            drag,
            doc_p,
            active.off_x,
            active.off_y,
            shift_down,
            alt_down,
        );
        let _ = ctrl_down;
        intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
            layer_id: drag.layer_id,
            item: updated,
            gesture_id: Some(drag.gesture_id.clone()),
        }));
    }
    if primary_released || !primary_down {
        vector_canvas.path_drag = None;
    }
    true
}

/// Paints crisp `egui::Painter` overlays for Shape preview, Pen/Bézier path, PathSelect nodes,
/// and Free Transform (`Ctrl+T`) quad + handles + pivot.
#[allow(clippy::too_many_arguments)]
pub fn paint_vector_and_transform_overlays(
    stage_painter: &egui::Painter,
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: &ViewportTransform,
    accent: Color32,
    shift_down: bool,
    alt_down: bool,
    shape_opts: &ShapeToolOptions,
    pen_draft: &PenDraftState,
    transform_session: Option<&TransformSession>,
    vector_canvas: &VectorCanvasState,
) {
    // 1. Shape drag live preview
    if state.active_tool == EditorTool::Shape
        && let Some(drag) = &vector_canvas.shape_drag
    {
        let item = build_shape_vector_item(
            drag.start_px,
            drag.current_px,
            shape_opts,
            state.fg_color,
            state.bg_color,
            shift_down,
            alt_down,
        );
        let sps = geometry_to_subpaths(&item.geometry, item.transform, shape_opts.stroke_width_px);
        for sp in sps {
            if sp.points.len() >= 2 {
                let mut pts: Vec<Pos2> = sp
                    .points
                    .iter()
                    .map(|&[x, y]| doc_to_screen(tf, x as f32, y as f32))
                    .collect();
                if sp.closed && pts.len() >= 3 {
                    pts.push(pts[0]);
                }
                stage_painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(2.0, Color32::WHITE),
                ));
                stage_painter.add(egui::Shape::line(pts, Stroke::new(1.2, accent)));
            }
        }
    }

    // 2. Pen / Bézier draft path overlay
    if !pen_draft.anchors.is_empty()
        && matches!(state.active_tool, EditorTool::Pen | EditorTool::Shape)
    {
        let cmds = pen_draft.to_path_commands();
        let sps = flatten_path_commands(&cmds, pen_draft.closed);
        for sp in sps {
            if sp.points.len() >= 2 {
                let mut pts: Vec<Pos2> = sp
                    .points
                    .iter()
                    .map(|&[x, y]| doc_to_screen(tf, x as f32, y as f32))
                    .collect();
                if sp.closed && pts.len() >= 3 {
                    pts.push(pts[0]);
                }
                stage_painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(2.0, Color32::from_rgba_unmultiplied(0, 0, 0, 140)),
                ));
                stage_painter.add(egui::Shape::line(pts, Stroke::new(1.5, accent)));
            }
        }

        // Rubber-band preview from last anchor to cursor
        if state.active_tool == EditorTool::Pen
            && !pen_draft.closed
            && !pen_draft.dragging_handle
            && let (Some(last), Some(cur)) = (pen_draft.anchors.last(), pen_draft.cursor_px)
        {
            let rb_cmds = if let Some(ho) = last.handle_out {
                vec![
                    VectorPathCommand::MoveTo {
                        x: last.pos[0],
                        y: last.pos[1],
                    },
                    VectorPathCommand::CubicTo {
                        cx1: ho[0],
                        cy1: ho[1],
                        cx2: cur[0],
                        cy2: cur[1],
                        x: cur[0],
                        y: cur[1],
                    },
                ]
            } else {
                vec![
                    VectorPathCommand::MoveTo {
                        x: last.pos[0],
                        y: last.pos[1],
                    },
                    VectorPathCommand::LineTo {
                        x: cur[0],
                        y: cur[1],
                    },
                ]
            };
            let rb_sps = flatten_path_commands(&rb_cmds, false);
            for sp in rb_sps {
                if sp.points.len() >= 2 {
                    let pts: Vec<Pos2> = sp
                        .points
                        .iter()
                        .map(|&[x, y]| doc_to_screen(tf, x as f32, y as f32))
                        .collect();
                    stage_painter.add(egui::Shape::line(
                        pts,
                        Stroke::new(1.0, accent.gamma_multiply(0.65)),
                    ));
                }
            }
        }

        // Draw anchors and tangent handles
        for (idx, a) in pen_draft.anchors.iter().enumerate() {
            let p = doc_to_screen(tf, a.pos[0], a.pos[1]);
            for h in [a.handle_in, a.handle_out].into_iter().flatten() {
                let hp = doc_to_screen(tf, h[0], h[1]);
                stage_painter.line_segment([p, hp], Stroke::new(1.0, accent));
                stage_painter.circle_filled(hp, 3.0, Color32::WHITE);
                stage_painter.circle_stroke(hp, 3.0, Stroke::new(1.0, accent));
            }
            let r = Rect::from_center_size(p, Vec2::splat(if idx == 0 { 8.0 } else { 6.5 }));
            stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
            stage_painter.rect_stroke(
                r,
                CornerRadius::same(1),
                Stroke::new(1.5, accent),
                egui::StrokeKind::Middle,
            );
        }
    }

    // 3. Object (`V`) / Node (`A`) overlays on active Vector Layer
    if matches!(state.active_tool, EditorTool::Move | EditorTool::PathSelect)
        && let Some(layer_sum) = doc
            .active_layer_id
            .and_then(|aid| doc.layers.iter().find(|l| l.id == aid))
            .filter(|l| l.kind == LayerKind::Vector)
    {
        let off_x = layer_sum.offset_x as f32;
        let off_y = layer_sum.offset_y as f32;
        let items: Vec<VectorItem> = doc_store
            .read()
            .ok()
            .map(|s| {
                s.get(doc.id)
                    .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer_sum.id))
                    .and_then(|l| l.vector_data())
                    .map(|v| v.items.clone())
                    .unwrap_or_default()
            })
            .unwrap_or_default();

        let sel_id: Option<VectorItemId> = stage_painter
            .ctx()
            .data(|d| d.get_temp(selected_vector_item_id_key()));
        let active_item_id = sel_id.or_else(|| items.last().map(|it| it.id));

        for item in &items {
            let is_selected = Some(item.id) == active_item_id;
            let outline_col = if is_selected {
                accent
            } else {
                accent.gamma_multiply(0.55)
            };
            let sps = geometry_to_subpaths(&item.geometry, item.transform, 1.0);
            for sp in sps {
                if sp.points.len() >= 2 {
                    let mut pts: Vec<Pos2> = sp
                        .points
                        .iter()
                        .map(|&[x, y]| doc_to_screen(tf, x as f32 + off_x, y as f32 + off_y))
                        .collect();
                    if sp.closed && pts.len() >= 3 {
                        pts.push(pts[0]);
                    }
                    stage_painter.add(egui::Shape::line(pts, Stroke::new(1.2, outline_col)));
                }
            }
            if is_selected && state.active_tool == EditorTool::Move {
                paint_parametric_handles(stage_painter, item, off_x, off_y, tf, accent);
            }
            if state.active_tool == EditorTool::PathSelect
                && let VectorGeometry::Path { commands, .. } = &item.geometry
            {
                for cmd in commands {
                    match *cmd {
                        VectorPathCommand::MoveTo { x, y } | VectorPathCommand::LineTo { x, y } => {
                            let tp = editor_core::apply_affine_point(
                                item.transform,
                                [f64::from(x), f64::from(y)],
                            );
                            let p = doc_to_screen(tf, tp[0] as f32 + off_x, tp[1] as f32 + off_y);
                            let r = Rect::from_center_size(p, Vec2::splat(7.0));
                            stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
                            stage_painter.rect_stroke(
                                r,
                                CornerRadius::same(1),
                                Stroke::new(1.5, accent),
                                egui::StrokeKind::Middle,
                            );
                        }
                        VectorPathCommand::CubicTo {
                            cx1,
                            cy1,
                            cx2,
                            cy2,
                            x,
                            y,
                        } => {
                            let ep = editor_core::apply_affine_point(
                                item.transform,
                                [f64::from(x), f64::from(y)],
                            );
                            let c1 = editor_core::apply_affine_point(
                                item.transform,
                                [f64::from(cx1), f64::from(cy1)],
                            );
                            let c2 = editor_core::apply_affine_point(
                                item.transform,
                                [f64::from(cx2), f64::from(cy2)],
                            );
                            let p_ep =
                                doc_to_screen(tf, ep[0] as f32 + off_x, ep[1] as f32 + off_y);
                            let p_c1 =
                                doc_to_screen(tf, c1[0] as f32 + off_x, c1[1] as f32 + off_y);
                            let p_c2 =
                                doc_to_screen(tf, c2[0] as f32 + off_x, c2[1] as f32 + off_y);
                            stage_painter.line_segment([p_ep, p_c2], Stroke::new(1.0, accent));
                            stage_painter.circle_filled(p_c1, 3.0, Color32::WHITE);
                            stage_painter.circle_stroke(p_c1, 3.0, Stroke::new(1.0, accent));
                            stage_painter.circle_filled(p_c2, 3.0, Color32::WHITE);
                            stage_painter.circle_stroke(p_c2, 3.0, Stroke::new(1.0, accent));
                            let r = Rect::from_center_size(p_ep, Vec2::splat(7.0));
                            stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
                            stage_painter.rect_stroke(
                                r,
                                CornerRadius::same(1),
                                Stroke::new(1.5, accent),
                                egui::StrokeKind::Middle,
                            );
                        }
                        VectorPathCommand::Close => {}
                    }
                }
            }
        }
    }

    // 4. Free Transform (`Ctrl+T`) interactive bounding quad + 8 handles + pivot crosshair
    if let Some(sess) = transform_session
        && sess.doc_id == doc.id
    {
        let quad = sess.current_quad();
        let sc: [Pos2; 4] = [
            doc_to_screen(tf, quad[0][0] as f32, quad[0][1] as f32),
            doc_to_screen(tf, quad[1][0] as f32, quad[1][1] as f32),
            doc_to_screen(tf, quad[2][0] as f32, quad[2][1] as f32),
            doc_to_screen(tf, quad[3][0] as f32, quad[3][1] as f32),
        ];

        // Subtle translucent tint inside quad
        stage_painter.add(egui::Shape::convex_polygon(
            sc.to_vec(),
            accent.gamma_multiply(0.06),
            Stroke::NONE,
        ));

        // Diagonal crossbars + outer quad border
        stage_painter.line_segment(
            [sc[0], sc[2]],
            Stroke::new(1.0, accent.gamma_multiply(0.35)),
        );
        stage_painter.line_segment(
            [sc[1], sc[3]],
            Stroke::new(1.0, accent.gamma_multiply(0.35)),
        );
        let border = vec![sc[0], sc[1], sc[2], sc[3], sc[0]];
        stage_painter.add(egui::Shape::line(
            border.clone(),
            Stroke::new(2.5, Color32::from_rgba_unmultiplied(0, 0, 0, 160)),
        ));
        stage_painter.add(egui::Shape::line(border, Stroke::new(1.5, accent)));

        // 4 corner + 4 edge midpoint handles
        for &c in &sc {
            let r = Rect::from_center_size(c, Vec2::splat(8.0));
            stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
            stage_painter.rect_stroke(
                r,
                CornerRadius::same(1),
                Stroke::new(1.5, accent),
                egui::StrokeKind::Middle,
            );
        }
        for e in 0..4 {
            let mid = Pos2::new(
                (sc[e].x + sc[(e + 1) % 4].x) * 0.5,
                (sc[e].y + sc[(e + 1) % 4].y) * 0.5,
            );
            let r = Rect::from_center_size(mid, Vec2::splat(7.0));
            stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
            stage_painter.rect_stroke(
                r,
                CornerRadius::same(1),
                Stroke::new(1.2, accent),
                egui::StrokeKind::Middle,
            );
        }

        // Pivot / Reference point crosshair
        let pivot_doc = [
            sess.pivot[0] + sess.translate[0],
            sess.pivot[1] + sess.translate[1],
        ];
        let pv = doc_to_screen(tf, pivot_doc[0] as f32, pivot_doc[1] as f32);
        stage_painter.circle_stroke(pv, 5.0, Stroke::new(1.5, accent));
        stage_painter.line_segment(
            [Pos2::new(pv.x - 8.0, pv.y), Pos2::new(pv.x + 8.0, pv.y)],
            Stroke::new(1.2, accent),
        );
        stage_painter.line_segment(
            [Pos2::new(pv.x, pv.y - 8.0), Pos2::new(pv.x, pv.y + 8.0)],
            Stroke::new(1.2, accent),
        );
    }
}

// ---------------------------------------------------------------------------
// On-Canvas Parametric & Bézier Direct-Manipulation Helpers
// ---------------------------------------------------------------------------

fn item_point_to_screen(
    item: &VectorItem,
    lx: f32,
    ly: f32,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
) -> Pos2 {
    let tp = editor_core::apply_affine_point(item.transform, [f64::from(lx), f64::from(ly)]);
    doc_to_screen(tf, tp[0] as f32 + off_x, tp[1] as f32 + off_y)
}

fn bbox_8_handles_screen(
    bounds: [f32; 4],
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
) -> [Pos2; 8] {
    let [x0, y0, x1, y1] = bounds;
    let mx = (x0 + x1) * 0.5;
    let my = (y0 + y1) * 0.5;
    [
        doc_to_screen(tf, x0 + off_x, y0 + off_y), // 0: TL
        doc_to_screen(tf, x1 + off_x, y0 + off_y), // 1: TR
        doc_to_screen(tf, x1 + off_x, y1 + off_y), // 2: BR
        doc_to_screen(tf, x0 + off_x, y1 + off_y), // 3: BL
        doc_to_screen(tf, mx + off_x, y0 + off_y), // 4: Top
        doc_to_screen(tf, x1 + off_x, my + off_y), // 5: Right
        doc_to_screen(tf, mx + off_x, y1 + off_y), // 6: Bottom
        doc_to_screen(tf, x0 + off_x, my + off_y), // 7: Left
    ]
}

fn rect_corner_radius_handle_screen(
    item: &VectorItem,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
) -> Option<Pos2> {
    let VectorGeometry::Rect {
        x,
        y,
        width,
        height,
        corner_radius,
    } = item.geometry
    else {
        return None;
    };
    let (x0, w) = if width >= 0.0 {
        (x, width)
    } else {
        (x + width, -width)
    };
    let (y0, h) = if height >= 0.0 {
        (y, height)
    } else {
        (y + height, -height)
    };
    let inset = corner_radius
        .max(0.0)
        .min(w * 0.45)
        .min(h * 0.45)
        .max(8.0 / tf.effective_scale.max(0.1));
    Some(item_point_to_screen(
        item,
        x0 + inset,
        y0 + inset,
        off_x,
        off_y,
        tf,
    ))
}

fn polygon_special_handles_screen(
    item: &VectorItem,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
) -> Option<(Pos2, Option<Pos2>)> {
    let VectorGeometry::Polygon {
        cx,
        cy,
        radius,
        sides,
        star,
        inner_radius_ratio,
        rotation_deg,
    } = item.geometry
    else {
        return None;
    };
    let n = sides.max(3) as f32;
    let r_out = radius.abs().max(1.0);
    let base_ang = rotation_deg.to_radians() - std::f32::consts::FRAC_PI_2;
    let apex = item_point_to_screen(
        item,
        cx + r_out * base_ang.cos(),
        cy + r_out * base_ang.sin(),
        off_x,
        off_y,
        tf,
    );
    let inner = if star {
        let ang_in = base_ang + std::f32::consts::PI / n;
        let r_in = r_out * inner_radius_ratio.clamp(0.05, 0.99);
        Some(item_point_to_screen(
            item,
            cx + r_in * ang_in.cos(),
            cy + r_in * ang_in.sin(),
            off_x,
            off_y,
            tf,
        ))
    } else {
        None
    };
    Some((apex, inner))
}

fn paint_parametric_handles(
    painter: &egui::Painter,
    item: &VectorItem,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
    accent: Color32,
) {
    let orange = Color32::from_rgb(245, 165, 50);

    // Line: draw 2 endpoint circle handles directly (skip 8-handle bbox)
    if let VectorGeometry::Line { x0, y0, x1, y1, .. } = item.geometry {
        let p1 = item_point_to_screen(item, x0, y0, off_x, off_y, tf);
        let p2 = item_point_to_screen(item, x1, y1, off_x, off_y, tf);
        for p in [p1, p2] {
            painter.circle_filled(p, 5.0, Color32::WHITE);
            painter.circle_stroke(p, 5.0, Stroke::new(1.8, accent));
        }
        return;
    }

    // Bounding box + 8 resize handles for Rect / Ellipse / Polygon / Path
    if let Some(bounds) = vector_item_bounds(item) {
        let hs = bbox_8_handles_screen(bounds, off_x, off_y, tf);
        let bbox_rect = Rect::from_two_pos(hs[0], hs[2]);
        painter.rect_stroke(
            bbox_rect,
            0.0,
            Stroke::new(1.0, accent.gamma_multiply(0.75)),
            egui::StrokeKind::Middle,
        );
        for (i, &p) in hs.iter().enumerate() {
            let sz = if i < 4 { 7.5 } else { 6.5 };
            let r = Rect::from_center_size(p, Vec2::splat(sz));
            painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
            painter.rect_stroke(
                r,
                CornerRadius::same(1),
                Stroke::new(1.4, accent),
                egui::StrokeKind::Middle,
            );
        }
    }

    // Rect live Corner Radius handle
    if let Some(cp) = rect_corner_radius_handle_screen(item, off_x, off_y, tf) {
        painter.circle_filled(cp, 4.5, Color32::WHITE);
        painter.circle_stroke(cp, 4.5, Stroke::new(1.6, orange));
    }

    // Polygon / Star apex (Radius+Rotation) & Star Inner Ratio handle
    if let Some((apex, inner_opt)) = polygon_special_handles_screen(item, off_x, off_y, tf) {
        painter.circle_filled(apex, 4.8, Color32::WHITE);
        painter.circle_stroke(apex, 4.8, Stroke::new(1.6, accent));
        if let Some(inner) = inner_opt {
            painter.circle_filled(inner, 4.8, orange);
            painter.circle_stroke(inner, 4.8, Stroke::new(1.4, Color32::WHITE));
        }
    }
}

fn hit_test_parametric_handles(
    item: &VectorItem,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
    pointer: Pos2,
) -> Option<(VectorItem, PathDragKind)> {
    // 1. Line endpoints
    if let VectorGeometry::Line { x0, y0, x1, y1, .. } = item.geometry {
        let p1 = item_point_to_screen(item, x0, y0, off_x, off_y, tf);
        let p2 = item_point_to_screen(item, x1, y1, off_x, off_y, tf);
        if pointer.distance(p1) <= 10.0 {
            return Some((item.clone(), PathDragKind::LineEndpoint { end_idx: 0 }));
        }
        if pointer.distance(p2) <= 10.0 {
            return Some((item.clone(), PathDragKind::LineEndpoint { end_idx: 1 }));
        }
        return None;
    }

    // 2. Rect corner radius handle
    if let Some(cp) = rect_corner_radius_handle_screen(item, off_x, off_y, tf)
        && pointer.distance(cp) <= 9.0
    {
        return Some((item.clone(), PathDragKind::RectCornerRadius));
    }

    // 3. Polygon / Star apex & inner ratio handles
    if let Some((apex, inner_opt)) = polygon_special_handles_screen(item, off_x, off_y, tf) {
        if let Some(inner) = inner_opt
            && pointer.distance(inner) <= 9.5
        {
            return Some((item.clone(), PathDragKind::StarInnerRatio));
        }
        if pointer.distance(apex) <= 9.5 {
            return Some((item.clone(), PathDragKind::PolygonRadiusRotate));
        }
    }

    // 4. 8 Bounding-box resize handles
    if let Some(bounds) = vector_item_bounds(item) {
        let hs = bbox_8_handles_screen(bounds, off_x, off_y, tf);
        for (i, &p) in hs.iter().enumerate() {
            if pointer.distance(p) <= 9.0 {
                return Some((
                    item.clone(),
                    PathDragKind::ResizeHandle {
                        handle_idx: i as u8,
                        orig_bounds: bounds,
                    },
                ));
            }
        }
    }
    None
}

fn apply_path_select_drag(
    drag: &PathSelectDragState,
    doc_p: [f32; 2],
    off_x: f32,
    off_y: f32,
    shift_down: bool,
    alt_down: bool,
) -> VectorItem {
    let dx = f64::from(doc_p[0] - drag.start_px[0]);
    let dy = f64::from(doc_p[1] - drag.start_px[1]);
    let mut updated = drag.base_item.clone();

    match drag.kind {
        PathDragKind::TranslateItem { orig_tx, orig_ty } => {
            updated.transform[4] = orig_tx + dx;
            updated.transform[5] = orig_ty + dy;
        }
        PathDragKind::RectCornerRadius => {
            if let Ok(inv) = editor_core::invert_affine_2d(updated.transform) {
                let local = editor_core::apply_affine_point(
                    inv,
                    [f64::from(doc_p[0] - off_x), f64::from(doc_p[1] - off_y)],
                );
                if let VectorGeometry::Rect {
                    x,
                    y,
                    width,
                    height,
                    corner_radius,
                } = &mut updated.geometry
                {
                    let (x0, w) = if *width >= 0.0 {
                        (*x, *width)
                    } else {
                        (*x + *width, -*width)
                    };
                    let (y0, h) = if *height >= 0.0 {
                        (*y, *height)
                    } else {
                        (*y + *height, -*height)
                    };
                    let max_r = (w.min(h) * 0.5).max(0.0);
                    let raw =
                        (((local[0] as f32 - x0) + (local[1] as f32 - y0)) * 0.5).clamp(0.0, max_r);
                    *corner_radius = if shift_down {
                        (raw / 4.0).round() * 4.0
                    } else {
                        raw.round()
                    };
                }
            }
        }
        PathDragKind::StarInnerRatio => {
            if let Ok(inv) = editor_core::invert_affine_2d(updated.transform) {
                let local = editor_core::apply_affine_point(
                    inv,
                    [f64::from(doc_p[0] - off_x), f64::from(doc_p[1] - off_y)],
                );
                if let VectorGeometry::Polygon {
                    cx,
                    cy,
                    radius,
                    inner_radius_ratio,
                    ..
                } = &mut updated.geometry
                {
                    let dist = (local[0] as f32 - *cx).hypot(local[1] as f32 - *cy);
                    *inner_radius_ratio = (dist / radius.abs().max(1.0)).clamp(0.10, 0.95);
                }
            }
        }
        PathDragKind::PolygonRadiusRotate => {
            if let Ok(inv) = editor_core::invert_affine_2d(updated.transform) {
                let local = editor_core::apply_affine_point(
                    inv,
                    [f64::from(doc_p[0] - off_x), f64::from(doc_p[1] - off_y)],
                );
                if let VectorGeometry::Polygon {
                    cx,
                    cy,
                    radius,
                    rotation_deg,
                    ..
                } = &mut updated.geometry
                {
                    let vx = local[0] as f32 - *cx;
                    let vy = local[1] as f32 - *cy;
                    *radius = vx.hypot(vy).max(2.0);
                    let mut deg = (vy.atan2(vx) + std::f32::consts::FRAC_PI_2).to_degrees();
                    if shift_down {
                        deg = (deg / 15.0).round() * 15.0;
                    }
                    *rotation_deg = deg;
                }
            }
        }
        PathDragKind::LineEndpoint { end_idx } => {
            if let Ok(inv) = editor_core::invert_affine_2d(updated.transform) {
                let local = editor_core::apply_affine_point(
                    inv,
                    [f64::from(doc_p[0] - off_x), f64::from(doc_p[1] - off_y)],
                );
                if let VectorGeometry::Line { x0, y0, x1, y1, .. } = &mut updated.geometry {
                    let (ax, ay) = if end_idx == 0 { (*x1, *y1) } else { (*x0, *y0) };
                    let mut nx = local[0] as f32;
                    let mut ny = local[1] as f32;
                    if shift_down {
                        let vx = nx - ax;
                        let vy = ny - ay;
                        let len = vx.hypot(vy);
                        let ang = (vy.atan2(vx) / std::f32::consts::FRAC_PI_4).round()
                            * std::f32::consts::FRAC_PI_4;
                        nx = ax + len * ang.cos();
                        ny = ay + len * ang.sin();
                    }
                    if end_idx == 0 {
                        *x0 = nx;
                        *y0 = ny;
                    } else {
                        *x1 = nx;
                        *y1 = ny;
                    }
                }
            }
        }
        PathDragKind::ResizeHandle {
            handle_idx,
            orig_bounds,
        } => {
            let [ox0, oy0, ox1, oy1] = orig_bounds;
            let ow = (ox1 - ox0).max(1.0);
            let oh = (oy1 - oy0).max(1.0);
            let dxf = dx as f32;
            let dyf = dy as f32;
            let (mut nx0, mut ny0, mut nx1, mut ny1) = (ox0, oy0, ox1, oy1);
            let affects_left = matches!(handle_idx, 0 | 3 | 7);
            let affects_right = matches!(handle_idx, 1 | 2 | 5);
            let affects_top = matches!(handle_idx, 0 | 1 | 4);
            let affects_bottom = matches!(handle_idx, 2 | 3 | 6);
            if affects_left {
                nx0 += dxf;
                if alt_down {
                    nx1 -= dxf;
                }
            }
            if affects_right {
                nx1 += dxf;
                if alt_down {
                    nx0 -= dxf;
                }
            }
            if affects_top {
                ny0 += dyf;
                if alt_down {
                    ny1 -= dyf;
                }
            }
            if affects_bottom {
                ny1 += dyf;
                if alt_down {
                    ny0 -= dyf;
                }
            }
            if nx1 < nx0 + 2.0 {
                if affects_left {
                    nx0 = nx1 - 2.0;
                } else {
                    nx1 = nx0 + 2.0;
                }
            }
            if ny1 < ny0 + 2.0 {
                if affects_top {
                    ny0 = ny1 - 2.0;
                } else {
                    ny1 = ny0 + 2.0;
                }
            }
            if shift_down && handle_idx < 4 {
                let aspect = ow / oh;
                let nw = nx1 - nx0;
                let nh = (nw / aspect).max(2.0);
                if affects_top && !alt_down {
                    ny0 = ny1 - nh;
                } else if alt_down {
                    let cy = (oy0 + oy1) * 0.5;
                    ny0 = cy - nh * 0.5;
                    ny1 = cy + nh * 0.5;
                } else {
                    ny1 = ny0 + nh;
                }
            }

            let sx = f64::from(nx1 - nx0) / f64::from(ow);
            let sy = f64::from(ny1 - ny0) / f64::from(oh);
            let is_pure_translate = (updated.transform[0] - 1.0).abs() < 1e-6
                && updated.transform[1].abs() < 1e-6
                && updated.transform[2].abs() < 1e-6
                && (updated.transform[3] - 1.0).abs() < 1e-6;
            if is_pure_translate {
                let tx = updated.transform[4] as f32;
                let ty = updated.transform[5] as f32;
                match &mut updated.geometry {
                    VectorGeometry::Rect {
                        x,
                        y,
                        width,
                        height,
                        ..
                    } => {
                        *x = nx0 - tx;
                        *y = ny0 - ty;
                        *width = nx1 - nx0;
                        *height = ny1 - ny0;
                    }
                    VectorGeometry::Ellipse { cx, cy, rx, ry } => {
                        *cx = (nx0 + nx1) * 0.5 - tx;
                        *cy = (ny0 + ny1) * 0.5 - ty;
                        *rx = (nx1 - nx0) * 0.5;
                        *ry = (ny1 - ny0) * 0.5;
                    }
                    VectorGeometry::Polygon { cx, cy, radius, .. } => {
                        *cx = (nx0 + nx1) * 0.5 - tx;
                        *cy = (ny0 + ny1) * 0.5 - ty;
                        *radius = ((nx1 - nx0).min(ny1 - ny0) * 0.5).max(2.0);
                    }
                    _ => {
                        // Scale around top-left of orig_bounds via affine transform
                        let m = [
                            sx,
                            0.0,
                            0.0,
                            sy,
                            f64::from(nx0) - f64::from(ox0) * sx,
                            f64::from(ny0) - f64::from(oy0) * sy,
                        ];
                        updated.transform = editor_core::mul_affine_2d(m, updated.transform);
                    }
                }
            } else {
                let m = [
                    sx,
                    0.0,
                    0.0,
                    sy,
                    f64::from(nx0) - f64::from(ox0) * sx,
                    f64::from(ny0) - f64::from(oy0) * sy,
                ];
                updated.transform = editor_core::mul_affine_2d(m, updated.transform);
            }
        }
        PathDragKind::PathControlPoint { cmd_idx, slot } => {
            if let Ok(inv) = editor_core::invert_affine_2d(updated.transform) {
                let local = editor_core::apply_affine_point(
                    inv,
                    [f64::from(doc_p[0] - off_x), f64::from(doc_p[1] - off_y)],
                );
                if let VectorGeometry::Path { commands, .. } = &mut updated.geometry
                    && let Some(cmd) = commands.get_mut(cmd_idx)
                {
                    match (cmd, slot) {
                        (VectorPathCommand::MoveTo { x, y }, 0)
                        | (VectorPathCommand::LineTo { x, y }, 0)
                        | (VectorPathCommand::CubicTo { x, y, .. }, 0) => {
                            *x = local[0] as f32;
                            *y = local[1] as f32;
                        }
                        (VectorPathCommand::CubicTo { cx1, cy1, .. }, 1) => {
                            *cx1 = local[0] as f32;
                            *cy1 = local[1] as f32;
                        }
                        (VectorPathCommand::CubicTo { cx2, cy2, .. }, 2) => {
                            *cx2 = local[0] as f32;
                            *cy2 = local[1] as f32;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    updated
}

/// Toggles a `Path` segment ending at `cmd_idx` between Corner (`LineTo`) and Smooth (`CubicTo`).
fn toggle_path_anchor_smooth(item: &mut VectorItem, cmd_idx: usize) -> bool {
    let VectorGeometry::Path { commands, .. } = &mut item.geometry else {
        return false;
    };
    if cmd_idx == 0 || cmd_idx >= commands.len() {
        return false;
    }
    let prev_pt = match commands[cmd_idx - 1] {
        VectorPathCommand::MoveTo { x, y }
        | VectorPathCommand::LineTo { x, y }
        | VectorPathCommand::CubicTo { x, y, .. } => [x, y],
        VectorPathCommand::Close => return false,
    };
    match commands[cmd_idx] {
        VectorPathCommand::LineTo { x, y } => {
            let dx = x - prev_pt[0];
            let dy = y - prev_pt[1];
            // Create smooth cubic control handles offset slightly perpendicular to chord
            let nx = -dy * 0.15;
            let ny = dx * 0.15;
            commands[cmd_idx] = VectorPathCommand::CubicTo {
                cx1: prev_pt[0] + dx / 3.0 + nx,
                cy1: prev_pt[1] + dy / 3.0 + ny,
                cx2: prev_pt[0] + dx * 2.0 / 3.0 + nx,
                cy2: prev_pt[1] + dy * 2.0 / 3.0 + ny,
                x,
                y,
            };
            true
        }
        VectorPathCommand::CubicTo { x, y, .. } => {
            commands[cmd_idx] = VectorPathCommand::LineTo { x, y };
            true
        }
        _ => false,
    }
}

/// Inserts a new anchor vertex on the nearest segment of a `Path` item if `pointer` is within 8 pt.
fn try_insert_path_anchor_at(
    item: &VectorItem,
    off_x: f32,
    off_y: f32,
    tf: &ViewportTransform,
    pointer: Pos2,
) -> Option<VectorItem> {
    let VectorGeometry::Path { commands, .. } = &item.geometry else {
        return None;
    };
    let mut best: Option<(usize, f32, [f32; 2])> = None;
    let mut prev: Option<[f32; 2]> = None;
    for (ci, cmd) in commands.iter().enumerate() {
        let cur = match *cmd {
            VectorPathCommand::MoveTo { x, y } => {
                prev = Some([x, y]);
                continue;
            }
            VectorPathCommand::LineTo { x, y } | VectorPathCommand::CubicTo { x, y, .. } => [x, y],
            VectorPathCommand::Close => continue,
        };
        if let Some(p0) = prev {
            let s0 = item_point_to_screen(item, p0[0], p0[1], off_x, off_y, tf);
            let s1 = item_point_to_screen(item, cur[0], cur[1], off_x, off_y, tf);
            let ab = s1 - s0;
            let len_sq = ab.length_sq();
            if len_sq > 16.0 {
                let t = ((pointer - s0).dot(ab) / len_sq).clamp(0.05, 0.95);
                let proj = s0 + ab * t;
                let dist = pointer.distance(proj);
                if dist <= 8.0 && best.is_none_or(|b| dist < b.1) {
                    let lx = p0[0] + (cur[0] - p0[0]) * t;
                    let ly = p0[1] + (cur[1] - p0[1]) * t;
                    best = Some((ci, dist, [lx, ly]));
                }
            }
        }
        prev = Some(cur);
    }
    let (insert_idx, _, [nx, ny]) = best?;
    let mut out = item.clone();
    if let VectorGeometry::Path { commands, .. } = &mut out.geometry {
        commands.insert(insert_idx, VectorPathCommand::LineTo { x: nx, y: ny });
    }
    Some(out)
}
