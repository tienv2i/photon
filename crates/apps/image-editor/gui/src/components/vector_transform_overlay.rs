//! Interactive canvas input & crisp `egui::Painter` overlays for:
//! - Free Transform (`Ctrl+T`: Scale, Rotate, Skew, Distort, Perspective)
//! - Shape Tools (`U`: Rectangle, Ellipse, Polygon, Star, Line)
//! - Pen / Bézier Tool (`P`: Corner/Smooth/Cusp anchors + rubber-band preview)
//! - Path / Direct Select Tool (`A`: drag vector anchors, Bézier handles, and items)

use comp_egui_viewport::ViewportTransform;
use editor_core::{
    SharedDocumentStore, flatten_path_commands, geometry_to_subpaths,
    vector::{closing_anchor_alias, geometry_path_commands, geometry_to_bezier_path},
    vector_item_bounds,
};
use editor_protocol::{
    AlignAxis, AlignKind, DocumentId, DocumentSummary, EditorCommand, EditorObjectRef, EditorState,
    EditorTool, IDENTITY_AFFINE_2D, LayerEditTarget, LayerId, LayerKind, ObjectAlignReference,
    ObjectTransformTarget, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
    VectorPathCommand, VectorPathNodeRef, VectorPathNodeTarget, VectorStrokeStyle,
};
use egui::{
    Color32, CornerRadius, CursorIcon, Key, Mesh, Pos2, Rect, Stroke, TextureHandle, Ui, Vec2,
};

use super::{
    EditorUiIntent, ObjectCommitSelection, PenAnchor, PenDraftState, ShapeKind, ShapeOutputMode,
    ShapeToolOptions, TransformHandle, TransformMode, TransformSession,
};

#[derive(Debug, Clone)]
pub struct ShapeDragState {
    pub start_px: [f32; 2],
    pub current_px: [f32; 2],
    pub space_last_px: Option<[f32; 2]>,
}

#[derive(Debug, Clone)]
pub enum PathDragKind {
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
}

/// Base state for one object participating in a cross-layer drag.
#[derive(Debug, Clone)]
pub enum ObjectDragBase {
    Layer {
        layer_id: LayerId,
        offset_x: i32,
        offset_y: i32,
    },
    VectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
        transform: [f64; 6],
    },
}

/// One node captured at the start of a Path Select drag. Local coordinates are expressed in
/// the owning item's geometry space so multi-node drags can span transformed items/layers.
#[derive(Debug, Clone)]
pub struct PathNodeDragBase {
    pub node: VectorPathNodeRef,
    pub local: [f32; 2],
    pub transform: [f64; 6],
}

/// Multi-node drag shared by a single anchor or a whole node selection.
#[derive(Debug, Clone)]
pub struct PathNodeDragState {
    pub bases: Vec<PathNodeDragBase>,
    pub start_px: [f32; 2],
    pub gesture_id: String,
}

/// Drag state for multi-object selection (move / group bbox resize).
#[derive(Debug, Clone)]
pub struct VectorDragState {
    pub bases: Vec<ObjectDragBase>,
    pub base_bounds: [f32; 4],
    pub kind: VectorDragKind,
    pub start_px: [f32; 2],
    pub gesture_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorDragKind {
    Move,
    Resize(u8),
}

#[derive(Debug, Clone)]
pub struct PathSelectDragState {
    pub layer_id: LayerId,
    layer_offset: [f32; 2],
    pub base_item: VectorItem,
    pub kind: PathDragKind,
    pub start_px: [f32; 2],
    pub gesture_id: String,
}

#[derive(Debug, Default)]
pub struct VectorCanvasState {
    pub shape_drag: Option<ShapeDragState>,
    pub path_drag: Option<PathSelectDragState>,
    /// Ephemeral object selection, scoped to one document. Items carry their owning layer so
    /// equal `VectorItemId`s on different layers never collide.
    pub selected_objects: Vec<EditorObjectRef>,
    pub selection_doc: Option<DocumentId>,
    /// Last active layer for the primary selection; used by Path Select.
    pub selection_layer: Option<LayerId>,
    /// Bézier nodes selected as individual elements (cross-layer, independent of the active layer).
    pub selected_nodes: Vec<VectorPathNodeRef>,
    pub node_drag: Option<PathNodeDragState>,
    pub node_marquee_rect: Option<(Pos2, Rect)>,
    pub object_drag: Option<VectorDragState>,
    pub marquee_rect: Option<Rect>,
    /// Tool Options selection mode; pointer modifiers can override it.
    pub object_mode: super::ObjectSelectMode,
    /// Live Smart Guides emitted while dragging Transform, ObjectSelect, or PathSelect.
    pub active_snaps: Vec<super::canvas_stage::ActiveSnapLine>,
    /// Live Smart Distance Guides (`XX px`) emitted while moving objects/transform.
    pub active_distance_guides: Vec<super::canvas_stage::ActiveDistanceGuide>,
    /// Default fillet radius (px) for `PathNodeOp::RoundCorner`.
    pub node_round_radius_px: f32,
}

pub fn set_selected_objects(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    objects: Vec<EditorObjectRef>,
) {
    canvas.selection_doc = Some(doc_id);
    canvas.selection_layer = objects.last().map(|o| o.layer_id());
    let mut unique = Vec::new();
    for object in objects {
        if !unique.contains(&object) {
            unique.push(object);
        }
    }
    canvas.selected_objects = unique;
}

pub fn set_selected_vector_items(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    layer_id: LayerId,
    ids: Vec<VectorItemId>,
) {
    set_selected_objects(
        canvas,
        doc_id,
        ids.into_iter()
            .map(|item_id| EditorObjectRef::VectorItem { layer_id, item_id })
            .collect(),
    );
}

pub fn set_selected_layer_objects(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    ids: Vec<LayerId>,
) {
    set_selected_objects(
        canvas,
        doc_id,
        ids.into_iter()
            .map(|layer_id| EditorObjectRef::Layer { layer_id })
            .collect(),
    );
}

pub fn set_selected_path_nodes(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    nodes: Vec<VectorPathNodeRef>,
) {
    canvas.selection_doc = Some(doc_id);
    let mut unique = Vec::new();
    for node in nodes {
        if !unique.contains(&node) {
            unique.push(node);
        }
    }
    canvas.selected_nodes = unique;
}

pub fn select_path_node(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    node: VectorPathNodeRef,
    additive: bool,
    subtractive: bool,
) {
    if !additive && !subtractive && canvas.selected_nodes.contains(&node) {
        return;
    }
    let mut nodes = if additive || subtractive {
        canvas.selected_nodes.clone()
    } else {
        Vec::new()
    };
    if subtractive {
        nodes.retain(|n| *n != node);
    } else if let Some(pos) = nodes.iter().position(|n| *n == node) {
        if additive {
            nodes.remove(pos);
        }
    } else {
        nodes.push(node);
    }
    set_selected_path_nodes(canvas, doc_id, nodes);
}

pub fn clear_path_node_selection(canvas: &mut VectorCanvasState) {
    canvas.selected_nodes.clear();
    canvas.node_drag = None;
    canvas.node_marquee_rect = None;
}

pub fn selected_nodes_for_item(
    canvas: &VectorCanvasState,
    layer_id: LayerId,
    item_id: VectorItemId,
) -> Vec<VectorPathNodeRef> {
    canvas
        .selected_nodes
        .iter()
        .copied()
        .filter(|n| n.layer_id == layer_id && n.item_id == item_id)
        .collect()
}

pub fn selected_vector_refs(canvas: &VectorCanvasState) -> Vec<(LayerId, VectorItemId)> {
    canvas
        .selected_objects
        .iter()
        .filter_map(|object| match object {
            EditorObjectRef::VectorItem { layer_id, item_id } => Some((*layer_id, *item_id)),
            EditorObjectRef::Layer { .. } => None,
        })
        .collect()
}

pub fn selected_vector_items<'a>(
    items: &'a [VectorItem],
    canvas: &VectorCanvasState,
    layer_id: LayerId,
) -> Vec<&'a VectorItem> {
    items
        .iter()
        .filter(|it| {
            canvas
                .selected_objects
                .contains(&EditorObjectRef::VectorItem {
                    layer_id,
                    item_id: it.id,
                })
        })
        .collect()
}

#[derive(Debug, Clone)]
struct CanvasObject {
    reference: EditorObjectRef,
    layer_id: LayerId,
    off_x: f32,
    off_y: f32,
    bounds: [f32; 4],
    item: Option<VectorItem>,
}

fn layer_is_effectively_editable(
    doc: &DocumentSummary,
    layer: &editor_protocol::LayerSummary,
) -> bool {
    if !layer.visible || layer.locked {
        return false;
    }
    let mut parent = layer.parent_id;
    let mut guard = 0usize;
    while let Some(pid) = parent {
        guard += 1;
        if guard > doc.layers.len() {
            break;
        }
        if let Some(pl) = doc.layers.iter().find(|l| l.id == pid) {
            if !pl.visible || pl.locked {
                return false;
            }
            parent = pl.parent_id;
        } else {
            break;
        }
    }
    true
}

fn collect_canvas_objects(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
) -> Vec<CanvasObject> {
    let guard = doc_store.read().ok();
    let mut out = Vec::new();
    for layer in doc.layers.iter().rev() {
        if !layer_is_effectively_editable(doc, layer)
            || matches!(layer.kind, LayerKind::Adjustment | LayerKind::Group)
        {
            continue;
        }
        let off_x = layer.offset_x as f32;
        let off_y = layer.offset_y as f32;
        match layer.kind {
            LayerKind::Vector => {
                let items = guard
                    .as_ref()
                    .and_then(|g| g.get(doc.id))
                    .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer.id))
                    .and_then(|l| l.vector_data())
                    .map(|v| v.items.clone())
                    .unwrap_or_default();
                for item in items.into_iter().rev() {
                    if !item.visible || item.locked {
                        continue;
                    }
                    let Some([x0, y0, x1, y1]) = vector_item_bounds(&item) else {
                        continue;
                    };
                    out.push(CanvasObject {
                        reference: EditorObjectRef::VectorItem {
                            layer_id: layer.id,
                            item_id: item.id,
                        },
                        layer_id: layer.id,
                        off_x,
                        off_y,
                        bounds: [x0 + off_x, y0 + off_y, x1 + off_x, y1 + off_y],
                        item: Some(item),
                    });
                }
            }
            LayerKind::Raster | LayerKind::Text => {
                let Some([x0, y0, x1, y1]) = layer.bounds_px else {
                    continue;
                };
                out.push(CanvasObject {
                    reference: EditorObjectRef::Layer { layer_id: layer.id },
                    layer_id: layer.id,
                    off_x,
                    off_y,
                    bounds: [x0 as f32, y0 as f32, x1 as f32, y1 as f32],
                    item: None,
                });
            }
            LayerKind::Adjustment | LayerKind::Group => {}
        }
    }
    out
}

fn layer_has_alpha_at(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    layer_id: LayerId,
    layer_offset: [f32; 2],
    doc_p: [f32; 2],
) -> bool {
    let Ok(guard) = doc_store.read() else {
        return false;
    };
    let Some(surface) = guard
        .get(doc.id)
        .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer_id))
        .and_then(|l| l.render_surface())
    else {
        return false;
    };
    let lx = (doc_p[0] - layer_offset[0]).round() as i64;
    let ly = (doc_p[1] - layer_offset[1]).round() as i64;
    surface.get_pixel(lx, ly)[3] > 0
}

fn hit_canvas_object(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    doc_p: [f32; 2],
    vector_only: bool,
) -> Option<CanvasObject> {
    for object in collect_canvas_objects(doc, doc_store) {
        if vector_only && object.item.is_none() {
            continue;
        }
        let [x0, y0, x1, y1] = object.bounds;
        let inside_bounds = doc_p[0] >= x0 - 6.0
            && doc_p[0] <= x1 + 6.0
            && doc_p[1] >= y0 - 6.0
            && doc_p[1] <= y1 + 6.0;
        if !inside_bounds {
            continue;
        }
        if object.item.is_some()
            || layer_has_alpha_at(
                doc,
                doc_store,
                object.layer_id,
                [object.off_x, object.off_y],
                doc_p,
            )
        {
            return Some(object);
        }
    }
    None
}

fn selected_canvas_bases(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
) -> (Vec<ObjectDragBase>, [f32; 4]) {
    let mut bases = Vec::new();
    let mut bounds = Vec::new();
    for object in collect_canvas_objects(doc, doc_store) {
        if !canvas.selected_objects.contains(&object.reference) {
            continue;
        }
        bounds.push(object.bounds);
        match (&object.reference, object.item.as_ref()) {
            (EditorObjectRef::Layer { layer_id }, _) => {
                let layer = doc.layers.iter().find(|l| l.id == *layer_id);
                bases.push(ObjectDragBase::Layer {
                    layer_id: *layer_id,
                    offset_x: layer.map(|l| l.offset_x).unwrap_or(0),
                    offset_y: layer.map(|l| l.offset_y).unwrap_or(0),
                });
            }
            (EditorObjectRef::VectorItem { layer_id, item_id }, Some(item)) => {
                bases.push(ObjectDragBase::VectorItem {
                    layer_id: *layer_id,
                    item_id: *item_id,
                    transform: item.transform,
                });
            }
            _ => {}
        }
    }
    (
        bases,
        union_bounds_f32(&bounds).unwrap_or([0.0, 0.0, 1.0, 1.0]),
    )
}

fn selected_object_transform_targets(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
    dx: f64,
    dy: f64,
) -> Vec<ObjectTransformTarget> {
    let mut targets = Vec::new();
    for object in collect_canvas_objects(doc, doc_store) {
        if !canvas.selected_objects.contains(&object.reference) {
            continue;
        }
        match (&object.reference, object.item.as_ref()) {
            (EditorObjectRef::Layer { layer_id }, _) => {
                let layer = doc.layers.iter().find(|l| l.id == *layer_id);
                if let Some(layer) = layer {
                    targets.push(ObjectTransformTarget::Layer {
                        layer_id: *layer_id,
                        offset_x: layer.offset_x.saturating_add(dx.round() as i32),
                        offset_y: layer.offset_y.saturating_add(dy.round() as i32),
                    });
                }
            }
            (EditorObjectRef::VectorItem { layer_id, item_id }, Some(item)) => {
                let mut transform = item.transform;
                transform[4] += dx;
                transform[5] += dy;
                targets.push(ObjectTransformTarget::VectorItem {
                    layer_id: *layer_id,
                    item_id: *item_id,
                    transform,
                });
            }
            _ => {}
        }
    }
    targets
}

fn push_activate_layer_intent(intents: &mut Vec<EditorUiIntent>, layer_id: LayerId) {
    intents.push(EditorUiIntent::Command(EditorCommand::SelectLayers {
        layer_ids: vec![layer_id],
        active_layer_id: Some(layer_id),
    }));
}

pub fn primary_selected_object(canvas: &VectorCanvasState) -> Option<EditorObjectRef> {
    canvas.selected_objects.last().copied()
}

pub fn select_object(
    canvas: &mut VectorCanvasState,
    doc_id: DocumentId,
    object: EditorObjectRef,
    additive: bool,
    subtractive: bool,
) {
    let mut objects = if additive {
        canvas.selected_objects.clone()
    } else {
        Vec::new()
    };
    if subtractive {
        objects.retain(|it| *it != object);
    } else if additive {
        if let Some(pos) = objects.iter().position(|it| *it == object) {
            objects.remove(pos);
        } else {
            objects.push(object);
        }
    } else {
        objects = vec![object];
    }
    set_selected_objects(canvas, doc_id, objects);
}

pub fn clear_vector_selection(canvas: &mut VectorCanvasState) {
    canvas.selected_objects.clear();
    canvas.marquee_rect = None;
    canvas.object_drag = None;
    canvas.path_drag = None;
    clear_path_node_selection(canvas);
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
        ..Default::default()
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
        ..Default::default()
    }
}

/// Resolves a Shape/Pen commit against the active target layer instead of the tool kind.
pub fn resolve_shape_output(
    doc: &DocumentSummary,
    mut item: VectorItem,
    opts: &ShapeToolOptions,
) -> (EditorCommand, ObjectCommitSelection) {
    let active = doc
        .active_layer_id
        .and_then(|id| doc.layers.iter().find(|l| l.id == id));
    let active_kind = active.map(|l| l.kind);
    let editable = active.is_some_and(|l| !l.locked);

    if opts.output_mode == ShapeOutputMode::Pixels {
        if active_kind == Some(LayerKind::Raster) && editable {
            return (
                EditorCommand::RasterizeShapeToLayer { item },
                ObjectCommitSelection::Clear,
            );
        }
        return (
            EditorCommand::RasterizeShapeToNewLayer { item, name: None },
            ObjectCommitSelection::LayerObject,
        );
    }

    if opts.output_mode == ShapeOutputMode::Path {
        let (commands, closed) = geometry_to_bezier_path(&item.geometry);
        item.geometry = VectorGeometry::Path { commands, closed };
    }

    if active_kind == Some(LayerKind::Raster) && editable && !opts.new_layer_per_shape {
        return (
            EditorCommand::RasterizeShapeToLayer { item },
            ObjectCommitSelection::Clear,
        );
    }

    if active_kind == Some(LayerKind::Vector) && editable {
        return (
            EditorCommand::AddVectorItem {
                layer_id: active.map(|l| l.id),
                item,
                force_new_layer: opts.new_layer_per_shape,
            },
            ObjectCommitSelection::VectorItem,
        );
    }

    // Raster/Text/Adjustment/Group (or locked target): never draw directly. Create a
    // vector layer and commit the geometry/path there.
    (
        EditorCommand::AddVectorItem {
            layer_id: None,
            item,
            force_new_layer: true,
        },
        ObjectCommitSelection::VectorItem,
    )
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
) -> Option<TransformHandle> {
    if sess.mode == TransformMode::Warp {
        for (i, pt) in sess.warp_grid.iter().enumerate() {
            let sp = doc_to_screen(tf, pt[0] as f32, pt[1] as f32);
            if pointer.distance(sp) <= 10.0 {
                return Some(TransformHandle::WarpPoint(i));
            }
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for pt in &sess.warp_grid {
            min_x = min_x.min(pt[0]);
            min_y = min_y.min(pt[1]);
            max_x = max_x.max(pt[0]);
            max_y = max_y.max(pt[1]);
        }
        let doc_p = screen_to_doc(tf, pointer);
        if f64::from(doc_p[0]) >= min_x
            && f64::from(doc_p[0]) <= max_x
            && f64::from(doc_p[1]) >= min_y
            && f64::from(doc_p[1]) <= max_y
        {
            return Some(TransformHandle::Move);
        }
        return None;
    }

    let quad = sess.current_quad();
    let sc: [Pos2; 4] = [
        doc_to_screen(tf, quad[0][0] as f32, quad[0][1] as f32),
        doc_to_screen(tf, quad[1][0] as f32, quad[1][1] as f32),
        doc_to_screen(tf, quad[2][0] as f32, quad[2][1] as f32),
        doc_to_screen(tf, quad[3][0] as f32, quad[3][1] as f32),
    ];

    // Pivot hit (affine modes)
    if !sess.use_homography {
        let pivot_doc = [
            sess.pivot[0] + sess.translate[0],
            sess.pivot[1] + sess.translate[1],
        ];
        let pivot_sc = doc_to_screen(tf, pivot_doc[0] as f32, pivot_doc[1] as f32);
        if pointer.distance(pivot_sc) <= 9.0 {
            return Some(TransformHandle::Pivot);
        }
    }

    // Corner handles (all modes except Rotate & Skew)
    if !matches!(sess.mode, TransformMode::Rotate | TransformMode::Skew) {
        for (i, &c) in sc.iter().enumerate() {
            if pointer.distance(c) <= 10.0 {
                return Some(TransformHandle::Corner(i));
            }
        }
    }

    // Edge midpoint handles (Free, Scale, Skew, Distort)
    if !matches!(
        sess.mode,
        TransformMode::Rotate | TransformMode::Perspective
    ) {
        for e in 0..4 {
            let mid = Pos2::new(
                (sc[e].x + sc[(e + 1) % 4].x) * 0.5,
                (sc[e].y + sc[(e + 1) % 4].y) * 0.5,
            );
            if pointer.distance(mid) <= 9.0 {
                return Some(TransformHandle::Edge(e));
            }
        }
    }

    let doc_p = screen_to_doc(tf, pointer);
    if point_in_quad([f64::from(doc_p[0]), f64::from(doc_p[1])], quad) {
        Some(TransformHandle::Move)
    } else if matches!(sess.mode, TransformMode::Free | TransformMode::Rotate) {
        Some(TransformHandle::Rotate)
    } else {
        None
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

    vector_canvas.active_snaps.clear();
    vector_canvas.active_distance_guides.clear();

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
                .or_else(|| hit_test_transform_handle(tf, sess, pos));
            let cursor = match h {
                Some(
                    TransformHandle::Move | TransformHandle::Pivot | TransformHandle::WarpPoint(_),
                ) => CursorIcon::Move,
                Some(TransformHandle::Rotate) => CursorIcon::Alias,
                Some(TransformHandle::Corner(0 | 2)) => CursorIcon::ResizeNwSe,
                Some(TransformHandle::Corner(1 | 3)) => CursorIcon::ResizeNeSw,
                Some(TransformHandle::Edge(0 | 2)) => CursorIcon::ResizeVertical,
                Some(TransformHandle::Edge(1 | 3)) => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::Default,
            };
            ui.ctx().set_cursor_icon(cursor);

            if primary_pressed && resp.hovered() {
                let doc_p = screen_to_doc(tf, pos);
                sess.active_handle = hit_test_transform_handle(tf, sess, pos);
                sess.perspective_axis = None;
                sess.drag_start_px = [f64::from(doc_p[0]), f64::from(doc_p[1])];
                sess.drag_start_translate = sess.translate;
                sess.drag_start_scale = sess.scale;
                sess.drag_start_angle_deg = sess.angle_deg;
                sess.drag_start_skew_deg = sess.skew_deg;
                sess.drag_start_quad = sess.current_quad();
                sess.drag_start_warp_grid = sess.warp_grid;
                sess.drag_start_pivot = sess.pivot;
                sess.drag_start_affine = sess.compute_affine_matrix();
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
            let [sx0, sy0, sx1, sy1] = sess.src_rect;
            let src_w = (sx1 - sx0).max(1.0);
            let src_h = (sy1 - sy0).max(1.0);
            let rad = sess.drag_start_angle_deg.to_radians();
            let (cos_a, sin_a) = (rad.cos(), rad.sin());
            // Delta projected into the box's unrotated local axes
            let ldx = cos_a * dx + sin_a * dy;
            let ldy = -sin_a * dx + cos_a * dy;

            match handle {
                TransformHandle::Pivot => {
                    let raw_pivot = [
                        (sess.drag_start_pivot[0] + sess.drag_start_translate[0] + dx) as f32,
                        (sess.drag_start_pivot[1] + sess.drag_start_translate[1] + dy) as f32,
                    ];
                    let q = sess.drag_start_quad;
                    let qcx = ((q[0][0] + q[1][0] + q[2][0] + q[3][0]) * 0.25) as f32;
                    let qcy = ((q[0][1] + q[1][1] + q[2][1] + q[3][1]) * 0.25) as f32;
                    let extra_x = [
                        q[0][0] as f32,
                        q[1][0] as f32,
                        q[2][0] as f32,
                        q[3][0] as f32,
                        qcx,
                    ];
                    let extra_y = [
                        q[0][1] as f32,
                        q[1][1] as f32,
                        q[2][1] as f32,
                        q[3][1] as f32,
                        qcy,
                    ];
                    let (sdx, sdy, lines) = super::canvas_stage::compute_point_snap_f32(
                        state,
                        doc,
                        doc_store,
                        raw_pivot,
                        doc.active_layer_id,
                        &[],
                        &extra_x,
                        &extra_y,
                        tf.effective_scale,
                        alt_down,
                    );
                    vector_canvas.active_snaps = lines;
                    let world_pivot =
                        [f64::from(raw_pivot[0] + sdx), f64::from(raw_pivot[1] + sdy)];
                    sess.pivot = sess.drag_start_pivot;
                    sess.translate = sess.drag_start_translate;
                    sess.set_world_pivot_preserving_quad(world_pivot);
                }
                TransformHandle::WarpPoint(idx) => {
                    if idx < 16 {
                        sess.warp_grid[idx] = [
                            sess.drag_start_warp_grid[idx][0] + dx,
                            sess.drag_start_warp_grid[idx][1] + dy,
                        ];
                        sess.warp_preset = "Custom".to_owned();
                    }
                }
                TransformHandle::Move => {
                    if sess.mode == TransformMode::Warp {
                        for i in 0..16 {
                            sess.warp_grid[i] = [
                                sess.drag_start_warp_grid[i][0] + dx,
                                sess.drag_start_warp_grid[i][1] + dy,
                            ];
                        }
                        return true;
                    }
                    let mut min_x = f32::INFINITY;
                    let mut min_y = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut max_y = f32::NEG_INFINITY;
                    for p in sess.drag_start_quad {
                        let px = (p[0] + dx) as f32;
                        let py = (p[1] + dy) as f32;
                        min_x = min_x.min(px);
                        min_y = min_y.min(py);
                        max_x = max_x.max(px);
                        max_y = max_y.max(py);
                    }
                    let (sdx, sdy, lines) = super::canvas_stage::compute_rect_snap_f32(
                        state,
                        doc,
                        doc_store,
                        [min_x, min_y, max_x, max_y],
                        doc.active_layer_id,
                        &[],
                        tf.effective_scale,
                        alt_down,
                    );
                    vector_canvas.active_snaps = lines;
                    vector_canvas.active_distance_guides =
                        super::canvas_stage::compute_distance_guides(
                            doc,
                            doc_store,
                            [min_x + sdx, min_y + sdy, max_x + sdx, max_y + sdy],
                            doc.active_layer_id,
                            &[],
                        );
                    let snap_dx = dx + f64::from(sdx);
                    let snap_dy = dy + f64::from(sdy);
                    if sess.use_homography {
                        for i in 0..4 {
                            sess.dst_quad[i] = [
                                sess.drag_start_quad[i][0] + snap_dx,
                                sess.drag_start_quad[i][1] + snap_dy,
                            ];
                        }
                    } else {
                        sess.translate = [
                            sess.drag_start_translate[0] + snap_dx,
                            sess.drag_start_translate[1] + snap_dy,
                        ];
                        sess.sync_quad_from_affine();
                    }
                }
                TransformHandle::Rotate => {
                    if sess.use_homography {
                        // Rotate the 4 homography corners around their centroid without wiping homography
                        let cx = sess.drag_start_quad.iter().map(|p| p[0]).sum::<f64>() * 0.25;
                        let cy = sess.drag_start_quad.iter().map(|p| p[1]).sum::<f64>() * 0.25;
                        let a0 = (sess.drag_start_px[1] - cy).atan2(sess.drag_start_px[0] - cx);
                        let a1 = (cur[1] - cy).atan2(cur[0] - cx);
                        let mut delta_deg = (a1 - a0).to_degrees();
                        if shift_down {
                            delta_deg = (delta_deg / 15.0).round() * 15.0;
                        }
                        let drad = delta_deg.to_radians();
                        let (rc, rs) = (drad.cos(), drad.sin());
                        let mut q = sess.drag_start_quad;
                        for p in &mut q {
                            let rx = p[0] - cx;
                            let ry = p[1] - cy;
                            p[0] = cx + rc * rx - rs * ry;
                            p[1] = cy + rs * rx + rc * ry;
                        }
                        if editor_core::is_convex_quad(q) {
                            sess.dst_quad = q;
                        }
                    } else {
                        let cx = sess.pivot[0] + sess.translate[0];
                        let cy = sess.pivot[1] + sess.translate[1];
                        let a0 = (sess.drag_start_px[1] - cy).atan2(sess.drag_start_px[0] - cx);
                        let a1 = (cur[1] - cy).atan2(cur[0] - cx);
                        let mut deg = sess.drag_start_angle_deg + (a1 - a0).to_degrees();
                        if shift_down {
                            deg = (deg / 15.0).round() * 15.0;
                        }
                        sess.angle_deg = deg;
                        sess.sync_quad_from_affine();
                    }
                }
                TransformHandle::Corner(ci) => {
                    let perspective = sess.mode == TransformMode::Perspective
                        || (ctrl_down && alt_down && shift_down);
                    let distort =
                        sess.mode == TransformMode::Distort || sess.use_homography || ctrl_down;
                    if perspective || distort {
                        sess.use_homography = true;
                        let mut q = sess.drag_start_quad;
                        if perspective {
                            // Lock perspective axis once pointer moves >= 3 px so partner never jumps
                            if sess.perspective_axis.is_none() && dx.abs().max(dy.abs()) >= 3.0 {
                                sess.perspective_axis = Some(dx.abs() >= dy.abs());
                            }
                            let horiz = sess.perspective_axis.unwrap_or(dx.abs() >= dy.abs());
                            if horiz {
                                let partner = match ci {
                                    0 => 1,
                                    1 => 0,
                                    2 => 3,
                                    _ => 2,
                                };
                                q[ci][0] += dx;
                                q[partner][0] -= dx;
                            } else {
                                let partner = match ci {
                                    0 => 3,
                                    3 => 0,
                                    1 => 2,
                                    _ => 1,
                                };
                                q[ci][1] += dy;
                                q[partner][1] -= dy;
                            }
                        } else {
                            q[ci] = [q[ci][0] + dx, q[ci][1] + dy];
                        }
                        if editor_core::is_convex_quad(q) {
                            sess.dst_quad = q;
                        }
                    } else {
                        let sign_x = if ci == 1 || ci == 2 { 1.0 } else { -1.0 };
                        let sign_y = if ci == 2 || ci == 3 { 1.0 } else { -1.0 };
                        let factor = if alt_down { 2.0 } else { 1.0 };
                        let mut sx =
                            (sess.drag_start_scale[0] + (sign_x * ldx * factor) / src_w).max(0.02);
                        let mut sy =
                            (sess.drag_start_scale[1] + (sign_y * ldy * factor) / src_h).max(0.02);
                        if shift_down || sess.lock_aspect {
                            let rx = sx / sess.drag_start_scale[0].max(1e-4);
                            let ry = sy / sess.drag_start_scale[1].max(1e-4);
                            let ratio = if (rx - 1.0).abs() >= (ry - 1.0).abs() {
                                rx
                            } else {
                                ry
                            };
                            sx = (sess.drag_start_scale[0] * ratio).max(0.02);
                            sy = (sess.drag_start_scale[1] * ratio).max(0.02);
                        }
                        sess.scale = [sx, sy];
                        sess.translate = sess.drag_start_translate;
                        if !alt_down {
                            // Keep opposite corner pinned at its pre-drag world position
                            let opp_src = match ci {
                                0 => [sx1, sy1],
                                1 => [sx0, sy1],
                                2 => [sx0, sy0],
                                _ => [sx1, sy0],
                            };
                            let before =
                                editor_core::apply_affine_point(sess.drag_start_affine, opp_src);
                            let after = editor_core::apply_affine_point(
                                sess.compute_affine_matrix(),
                                opp_src,
                            );
                            sess.translate[0] += before[0] - after[0];
                            sess.translate[1] += before[1] - after[1];
                        }
                        sess.sync_quad_from_affine();
                    }
                }
                TransformHandle::Edge(ei) => {
                    if sess.mode == TransformMode::Distort || sess.use_homography {
                        sess.use_homography = true;
                        let mut q = sess.drag_start_quad;
                        let i0 = ei;
                        let i1 = (ei + 1) % 4;
                        q[i0] = [q[i0][0] + dx, q[i0][1] + dy];
                        q[i1] = [q[i1][0] + dx, q[i1][1] + dy];
                        if editor_core::is_convex_quad(q) {
                            sess.dst_quad = q;
                        }
                    } else if sess.mode == TransformMode::Skew || (ctrl_down && shift_down) {
                        sess.use_homography = false;
                        match ei {
                            0 | 2 => {
                                let sign = if ei == 0 { -1.0 } else { 1.0 };
                                let eff_h = (src_h * sess.drag_start_scale[1]).max(1.0);
                                sess.skew_deg[0] = (sess.drag_start_skew_deg[0]
                                    + (sign * ldx / eff_h).atan().to_degrees())
                                .clamp(-75.0, 75.0);
                            }
                            _ => {
                                let sign = if ei == 3 { -1.0 } else { 1.0 };
                                let eff_w = (src_w * sess.drag_start_scale[0]).max(1.0);
                                sess.skew_deg[1] = (sess.drag_start_skew_deg[1]
                                    + (sign * ldy / eff_w).atan().to_degrees())
                                .clamp(-75.0, 75.0);
                            }
                        }
                        sess.sync_quad_from_affine();
                    } else {
                        let factor = if alt_down { 2.0 } else { 1.0 };
                        sess.scale = sess.drag_start_scale;
                        sess.translate = sess.drag_start_translate;
                        match ei {
                            0 => {
                                sess.scale[1] =
                                    (sess.drag_start_scale[1] - (ldy * factor) / src_h).max(0.02);
                            }
                            2 => {
                                sess.scale[1] =
                                    (sess.drag_start_scale[1] + (ldy * factor) / src_h).max(0.02);
                            }
                            3 => {
                                sess.scale[0] =
                                    (sess.drag_start_scale[0] - (ldx * factor) / src_w).max(0.02);
                            }
                            _ => {
                                sess.scale[0] =
                                    (sess.drag_start_scale[0] + (ldx * factor) / src_w).max(0.02);
                            }
                        }
                        if !alt_down {
                            let mx = (sx0 + sx1) * 0.5;
                            let my = (sy0 + sy1) * 0.5;
                            let opp_src = match ei {
                                0 => [mx, sy1],
                                1 => [sx0, my],
                                2 => [mx, sy0],
                                _ => [sx1, my],
                            };
                            let before =
                                editor_core::apply_affine_point(sess.drag_start_affine, opp_src);
                            let after = editor_core::apply_affine_point(
                                sess.compute_affine_matrix(),
                                opp_src,
                            );
                            sess.translate[0] += before[0] - after[0];
                            sess.translate[1] += before[1] - after[1];
                        }
                        sess.sync_quad_from_affine();
                    }
                }
            }
        }
        if primary_released {
            sess.active_handle = None;
            sess.perspective_axis = None;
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
                    let (command, selection) = resolve_shape_output(doc, item, shape_opts);
                    intents.push(EditorUiIntent::Command(command));
                    intents.push(EditorUiIntent::ObjectSelectionAfterCommit(selection));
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
            let mut doc_p = screen_to_doc(tf, pos);
            let start_snap_hit = pen_draft.anchors.len() >= 3
                && !pen_draft.closed
                && doc_to_screen(tf, pen_draft.anchors[0].pos[0], pen_draft.anchors[0].pos[1])
                    .distance(pos)
                    <= 12.0;

            if start_snap_hit && !pen_draft.dragging_handle {
                doc_p = pen_draft.anchors[0].pos;
            } else if !pen_draft.dragging_handle {
                let extra_x: Vec<f32> = pen_draft.anchors.iter().map(|a| a.pos[0]).collect();
                let extra_y: Vec<f32> = pen_draft.anchors.iter().map(|a| a.pos[1]).collect();
                let (sdx, sdy, lines) = super::canvas_stage::compute_point_snap_f32(
                    state,
                    doc,
                    doc_store,
                    doc_p,
                    None,
                    &[],
                    &extra_x,
                    &extra_y,
                    tf.effective_scale,
                    alt_down,
                );
                doc_p[0] += sdx;
                doc_p[1] += sdy;
                vector_canvas.active_snaps = lines;
            }
            pen_draft.cursor_px = Some(doc_p);

            let double_clicked = ui.input(|i| {
                i.pointer
                    .button_double_clicked(egui::PointerButton::Primary)
            });
            if double_clicked && canvas_pointer_active && pen_draft.anchors.len() >= 2 {
                // Drop a near-duplicate anchor created by the 2nd press of the double-click.
                let dup_tol = (5.0 / tf.effective_scale.max(1e-3)).max(2.0);
                if pen_draft.anchors.len() >= 3 {
                    let last = pen_draft.anchors[pen_draft.anchors.len() - 1].pos;
                    let prev = pen_draft.anchors[pen_draft.anchors.len() - 2].pos;
                    if (last[0] - prev[0]).hypot(last[1] - prev[1]) <= dup_tol {
                        pen_draft.anchors.pop();
                    }
                }
                pen_draft.closed = true;
                pen_draft.dragging_handle = false;
                intents.push(EditorUiIntent::PenCommitRequested);
                return true;
            }

            if primary_pressed && canvas_pointer_active {
                if pen_draft.closed {
                    // Start a fresh path if previous one was closed
                    pen_draft.clear();
                }
                if start_snap_hit {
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

    // Select handles whole objects. Path Select handles individual nodes.
    if matches!(
        state.active_tool,
        EditorTool::ObjectSelect | EditorTool::PathSelect
    ) {
        let mode = if state.active_tool == EditorTool::ObjectSelect {
            VectorEditMode::Object
        } else {
            VectorEditMode::Node
        };
        return handle_vector_item_edit(
            ui,
            resp,
            canvas_area,
            state,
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

/// All visible, editable Vector Layers in top-to-bottom order. Path Select is cross-layer:
/// the active layer is not special and every visible vector layer contributes selectable nodes.
fn visible_vector_layer_items(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
) -> Vec<ActiveVectorItems> {
    let guard = doc_store.read().ok();
    let mut out = Vec::new();
    for layer in doc.layers.iter().rev() {
        if !layer_is_effectively_editable(doc, layer) || layer.kind != LayerKind::Vector {
            continue;
        }
        let Some(items) = guard
            .as_ref()
            .and_then(|g| g.get(doc.id))
            .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer.id))
            .and_then(|l| l.vector_data())
            .map(|v| {
                v.items
                    .iter()
                    .filter(|item| item.visible && !item.locked)
                    .cloned()
                    .collect()
            })
        else {
            continue;
        };
        out.push(ActiveVectorItems {
            layer_id: layer.id,
            off_x: layer.offset_x as f32,
            off_y: layer.offset_y as f32,
            items,
        });
    }
    out
}

fn node_local_position(cmd: &VectorPathCommand, slot: u8) -> Option<[f32; 2]> {
    match (cmd, slot) {
        (VectorPathCommand::MoveTo { x, y }, 0)
        | (VectorPathCommand::LineTo { x, y }, 0)
        | (VectorPathCommand::CubicTo { x, y, .. }, 0) => Some([*x, *y]),
        (VectorPathCommand::CubicTo { cx1, cy1, .. }, 1) => Some([*cx1, *cy1]),
        (VectorPathCommand::CubicTo { cx2, cy2, .. }, 2) => Some([*cx2, *cy2]),
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct PathNodeHit {
    layer_id: LayerId,
    item: VectorItem,
    node: VectorPathNodeRef,
}

fn hit_canvas_path_node(
    layers: &[ActiveVectorItems],
    tf: &ViewportTransform,
    pointer: Pos2,
) -> Option<PathNodeHit> {
    let mut closest = None;
    let mut max_distance = 9.0;
    for active in layers {
        for item in active.items.iter().rev() {
            let commands = geometry_path_commands(&item.geometry);
            let closing_alias = closing_anchor_alias(&commands);
            for (cmd_idx, cmd) in commands.iter().enumerate() {
                for slot in 0..=2 {
                    if slot == 0 && closing_alias == Some(cmd_idx) {
                        continue;
                    }
                    let Some([x, y]) = node_local_position(cmd, slot) else {
                        continue;
                    };
                    let distance = pointer.distance(item_point_to_screen(
                        item,
                        x,
                        y,
                        active.off_x,
                        active.off_y,
                        tf,
                    ));
                    if distance < max_distance {
                        max_distance = distance;
                        closest = Some(PathNodeHit {
                            layer_id: active.layer_id,
                            item: item.clone(),
                            node: VectorPathNodeRef {
                                layer_id: active.layer_id,
                                item_id: item.id,
                                cmd_idx,
                                slot,
                            },
                        });
                    }
                }
            }
        }
    }
    closest
}

#[derive(Debug, Clone)]
struct PathNodeVisual {
    node: VectorPathNodeRef,
    screen: Pos2,
}

fn collect_path_node_visuals(
    layers: &[ActiveVectorItems],
    tf: &ViewportTransform,
) -> Vec<PathNodeVisual> {
    let mut out = Vec::new();
    for active in layers {
        for item in &active.items {
            if item.locked {
                continue;
            }
            let commands = geometry_path_commands(&item.geometry);
            let closing_alias = closing_anchor_alias(&commands);
            for (ci, cmd) in commands.iter().enumerate() {
                for slot in 0..=2 {
                    if slot == 0 && closing_alias == Some(ci) {
                        continue;
                    }
                    let Some([x, y]) = node_local_position(cmd, slot) else {
                        continue;
                    };
                    out.push(PathNodeVisual {
                        node: VectorPathNodeRef {
                            layer_id: active.layer_id,
                            item_id: item.id,
                            cmd_idx: ci,
                            slot,
                        },
                        screen: item_point_to_screen(item, x, y, active.off_x, active.off_y, tf),
                    });
                }
            }
        }
    }
    out
}

fn build_node_drag_bases(
    layers: &[ActiveVectorItems],
    nodes: &[VectorPathNodeRef],
) -> Vec<PathNodeDragBase> {
    let mut bases = Vec::new();
    for node in nodes {
        let Some(active) = layers.iter().find(|a| a.layer_id == node.layer_id) else {
            continue;
        };
        let Some(item) = active.items.iter().find(|it| it.id == node.item_id) else {
            continue;
        };
        let commands = geometry_path_commands(&item.geometry);
        let Some(cmd) = commands.get(node.cmd_idx) else {
            continue;
        };
        let Some(local) = node_local_position(cmd, node.slot) else {
            continue;
        };
        bases.push(PathNodeDragBase {
            node: *node,
            local,
            transform: item.transform,
        });
    }
    bases
}

/// Converts a document-space delta into each item's local geometry delta through the inverse
/// linear part of its affine transform (translation cancels because this is a delta vector).
fn local_delta_for_transform(transform: [f64; 6], dx: f64, dy: f64) -> [f32; 2] {
    let det = transform[0] * transform[3] - transform[1] * transform[2];
    if det.abs() < 1e-12 {
        return [dx as f32, dy as f32];
    }
    let inv = [
        transform[3] / det,
        -transform[2] / det,
        -transform[1] / det,
        transform[0] / det,
    ];
    [
        (inv[0] * dx + inv[1] * dy) as f32,
        (inv[2] * dx + inv[3] * dy) as f32,
    ]
}

fn node_targets_from_drag(drag: &PathNodeDragState, doc_p: [f32; 2]) -> Vec<VectorPathNodeTarget> {
    let dx = f64::from(doc_p[0] - drag.start_px[0]);
    let dy = f64::from(doc_p[1] - drag.start_px[1]);
    drag.bases
        .iter()
        .map(|base| {
            let [ldx, ldy] = local_delta_for_transform(base.transform, dx, dy);
            VectorPathNodeTarget {
                layer_id: base.node.layer_id,
                item_id: base.node.item_id,
                cmd_idx: base.node.cmd_idx,
                slot: base.node.slot,
                x: base.local[0] + ldx,
                y: base.local[1] + ldy,
            }
        })
        .collect()
}

fn nudge_node_targets(
    layers: &[ActiveVectorItems],
    nodes: &[VectorPathNodeRef],
    dx: f32,
    dy: f32,
) -> Vec<VectorPathNodeTarget> {
    let bases = build_node_drag_bases(layers, nodes);
    let pseudo = PathNodeDragState {
        bases,
        start_px: [0.0, 0.0],
        gesture_id: String::new(),
    };
    node_targets_from_drag(&pseudo, [dx, dy])
}

/// Scales and/or rotates all selected Bézier path nodes around their document-space centroid,
/// returning a single batch of [`VectorPathNodeTarget`]s for one atomic `MoveVectorPathNodes` Undo step.
pub fn transform_selected_nodes_targets(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    nodes: &[VectorPathNodeRef],
    scale: f32,
    angle_deg: f32,
) -> Vec<VectorPathNodeTarget> {
    let layers = visible_vector_layer_items(doc, doc_store);
    let bases = build_node_drag_bases(&layers, nodes);
    if bases.len() < 2 {
        return Vec::new();
    }
    let mut cx = 0.0f64;
    let mut cy = 0.0f64;
    let mut doc_pts = Vec::with_capacity(bases.len());
    for base in &bases {
        let off = layers
            .iter()
            .find(|l| l.layer_id == base.node.layer_id)
            .map(|l| [f64::from(l.off_x), f64::from(l.off_y)])
            .unwrap_or([0.0, 0.0]);
        let p = editor_core::apply_affine_point(
            base.transform,
            [f64::from(base.local[0]), f64::from(base.local[1])],
        );
        let dp = [p[0] + off[0], p[1] + off[1]];
        cx += dp[0];
        cy += dp[1];
        doc_pts.push(dp);
    }
    cx /= bases.len() as f64;
    cy /= bases.len() as f64;
    let rad = f64::from(angle_deg).to_radians();
    let (cos_a, sin_a) = (rad.cos(), rad.sin());
    let s = f64::from(scale);

    bases
        .iter()
        .zip(doc_pts.iter())
        .map(|(base, dp)| {
            let rx = (dp[0] - cx) * s;
            let ry = (dp[1] - cy) * s;
            let nx = cx + cos_a * rx - sin_a * ry;
            let ny = cy + sin_a * rx + cos_a * ry;
            let [ldx, ldy] = local_delta_for_transform(base.transform, nx - dp[0], ny - dp[1]);
            VectorPathNodeTarget {
                layer_id: base.node.layer_id,
                item_id: base.node.item_id,
                cmd_idx: base.node.cmd_idx,
                slot: base.node.slot,
                x: base.local[0] + ldx,
                y: base.local[1] + ldy,
            }
        })
        .collect()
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
        | PathDragKind::PolygonRadiusRotate => CursorIcon::Grab,
    }
}

fn union_bounds_f32(bounds: &[[f32; 4]]) -> Option<[f32; 4]> {
    let mut out: Option<[f32; 4]> = None;
    for &b in bounds {
        out = Some(match out {
            Some([x0, y0, x1, y1]) => [x0.min(b[0]), y0.min(b[1]), x1.max(b[2]), y1.max(b[3])],
            None => b,
        });
    }
    out
}

fn selected_canvas_objects(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
) -> Vec<CanvasObject> {
    collect_canvas_objects(doc, doc_store)
        .into_iter()
        .filter(|object| canvas.selected_objects.contains(&object.reference))
        .collect()
}

impl CanvasObject {
    fn transform_target(&self, doc: &DocumentSummary, dx: f64, dy: f64) -> ObjectTransformTarget {
        match (&self.reference, self.item.as_ref()) {
            (EditorObjectRef::VectorItem { layer_id, item_id }, Some(item)) => {
                let mut transform = item.transform;
                transform[4] += dx;
                transform[5] += dy;
                ObjectTransformTarget::VectorItem {
                    layer_id: *layer_id,
                    item_id: *item_id,
                    transform,
                }
            }
            (EditorObjectRef::Layer { layer_id }, _) => {
                let layer = doc.layers.iter().find(|l| l.id == *layer_id);
                ObjectTransformTarget::Layer {
                    layer_id: *layer_id,
                    offset_x: layer
                        .map(|l| l.offset_x)
                        .unwrap_or(0)
                        .saturating_add(dx.round() as i32),
                    offset_y: layer
                        .map(|l| l.offset_y)
                        .unwrap_or(0)
                        .saturating_add(dy.round() as i32),
                }
            }
            _ => ObjectTransformTarget::Layer {
                layer_id: self.layer_id,
                offset_x: dx.round() as i32,
                offset_y: dy.round() as i32,
            },
        }
    }
}

/// Align selected objects across layers into one batch of transforms.
pub fn align_selected_objects(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
    kind: AlignKind,
    reference: ObjectAlignReference,
) -> Vec<ObjectTransformTarget> {
    let selected = selected_canvas_objects(doc, doc_store, canvas);
    if selected.is_empty() {
        return Vec::new();
    }
    let all: Vec<[f32; 4]> = selected.iter().map(|object| object.bounds).collect();
    let target = match reference {
        ObjectAlignReference::Canvas => [0.0, 0.0, doc.width as f32, doc.height as f32],
        ObjectAlignReference::Selection => doc
            .selection
            .as_ref()
            .map(|s| {
                [
                    s.bounds_px[0] as f32,
                    s.bounds_px[1] as f32,
                    s.bounds_px[2] as f32,
                    s.bounds_px[3] as f32,
                ]
            })
            .unwrap_or([0.0, 0.0, doc.width as f32, doc.height as f32]),
        ObjectAlignReference::Auto => {
            if let Some(selection) = doc.selection.as_ref() {
                [
                    selection.bounds_px[0] as f32,
                    selection.bounds_px[1] as f32,
                    selection.bounds_px[2] as f32,
                    selection.bounds_px[3] as f32,
                ]
            } else if all.len() >= 2 {
                union_bounds_f32(&all).unwrap_or([0.0, 0.0, doc.width as f32, doc.height as f32])
            } else {
                [0.0, 0.0, doc.width as f32, doc.height as f32]
            }
        }
        ObjectAlignReference::KeyObject { item_id } => selected
            .iter()
            .find(|object| {
                matches!(object.reference, EditorObjectRef::VectorItem { item_id: id, .. } if id == item_id)
            })
            .map(|object| object.bounds)
            .unwrap_or_else(|| union_bounds_f32(&all).unwrap_or(all[0])),
    };

    selected
        .into_iter()
        .filter_map(|object| {
            let b = object.bounds;
            if matches!(
                (&object.reference, reference),
                (
                    EditorObjectRef::VectorItem { .. },
                    ObjectAlignReference::KeyObject { item_id }
                ) if matches!(object.reference, EditorObjectRef::VectorItem { item_id: id, .. } if id == item_id)
            ) {
                return None;
            }
            let (dx, dy) = match kind {
                AlignKind::Left => (target[0] - b[0], 0.0),
                AlignKind::CenterX => ((target[0] + target[2] - b[0] - b[2]) * 0.5, 0.0),
                AlignKind::Right => (target[2] - b[2], 0.0),
                AlignKind::Top => (0.0, target[1] - b[1]),
                AlignKind::CenterY => (0.0, (target[1] + target[3] - b[1] - b[3]) * 0.5),
                AlignKind::Bottom => (0.0, target[3] - b[3]),
            };
            if dx.abs() < 0.01 && dy.abs() < 0.01 {
                None
            } else {
                Some(object.transform_target(doc, f64::from(dx), f64::from(dy)))
            }
        })
        .collect()
}

/// Distribute selected objects across layers with equal edges/centers or fixed gaps.
pub fn distribute_selected_objects_spacing(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    canvas: &VectorCanvasState,
    axis: AlignAxis,
    gap_px: Option<i32>,
) -> Vec<ObjectTransformTarget> {
    let selected = selected_canvas_objects(doc, doc_store, canvas);
    let min_count = if gap_px.is_some() { 2 } else { 3 };
    if selected.len() < min_count {
        return Vec::new();
    }
    let is_horiz = axis == AlignAxis::Horizontal;
    let key = |b: [f32; 4]| -> f64 {
        if is_horiz {
            f64::from(b[0])
        } else {
            f64::from(b[1])
        }
    };
    let mut sorted = selected;
    sorted.sort_by(|a, b| key(a.bounds).total_cmp(&key(b.bounds)));
    let first = key(sorted.first().unwrap().bounds);
    let last = key(sorted.last().unwrap().bounds);
    let mut targets = Vec::new();
    if let Some(gap) = gap_px {
        let mut cursor = if is_horiz {
            sorted[0].bounds[2]
        } else {
            sorted[0].bounds[3]
        };
        for object in sorted.iter().skip(1) {
            let b = object.bounds;
            let desired = cursor + gap as f32;
            let delta = desired - if is_horiz { b[0] } else { b[1] };
            targets.push(object.transform_target(
                doc,
                if is_horiz { f64::from(delta) } else { 0.0 },
                if is_horiz { 0.0 } else { f64::from(delta) },
            ));
            cursor = desired + if is_horiz { b[2] - b[0] } else { b[3] - b[1] };
        }
    } else {
        let span = last - first;
        let sum_sizes: f64 = sorted
            .iter()
            .map(|object| {
                let b = object.bounds;
                if is_horiz {
                    f64::from(b[2] - b[0])
                } else {
                    f64::from(b[3] - b[1])
                }
            })
            .sum();
        let gap_f = (span - sum_sizes) / (sorted.len() - 1) as f64;
        let mut cursor = if is_horiz {
            f64::from(sorted[0].bounds[2])
        } else {
            f64::from(sorted[0].bounds[3])
        };
        for object in sorted.iter().skip(1).take(sorted.len().saturating_sub(2)) {
            let b = object.bounds;
            let desired = cursor + gap_f;
            let delta = desired
                - if is_horiz {
                    f64::from(b[0])
                } else {
                    f64::from(b[1])
                };
            targets.push(object.transform_target(
                doc,
                if is_horiz { delta } else { 0.0 },
                if is_horiz { 0.0 } else { delta },
            ));
            cursor = desired
                + if is_horiz {
                    f64::from(b[2] - b[0])
                } else {
                    f64::from(b[3] - b[1])
                };
        }
    }
    targets
}

#[allow(clippy::too_many_arguments)]
fn handle_vector_item_edit(
    ui: &Ui,
    resp: &egui::Response,
    canvas_area: Rect,
    state: &EditorState,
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
    if vector_canvas.selection_doc != Some(doc.id) {
        clear_vector_selection(vector_canvas);
        vector_canvas.selection_doc = Some(doc.id);
    }
    let active = active_vector_layer_items(doc, doc_store);
    if mode == VectorEditMode::Object
        && active.is_none()
        && (doc.selection.is_some() || doc.active_edit_target == LayerEditTarget::Mask)
    {
        return false;
    }
    let selected_items = active
        .as_ref()
        .map(|a| selected_vector_items(&a.items, vector_canvas, a.layer_id))
        .unwrap_or_default();

    if !ui.ctx().egui_wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            match mode {
                VectorEditMode::Object => {
                    clear_vector_selection(vector_canvas);
                    return true;
                }
                VectorEditMode::Node => {
                    if !vector_canvas.selected_nodes.is_empty() {
                        clear_path_node_selection(vector_canvas);
                    } else {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                            tool: EditorTool::ObjectSelect,
                        }));
                    }
                    return true;
                }
            }
        }
        if mode == VectorEditMode::Object {
            if !vector_canvas.selected_objects.is_empty()
                && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
            {
                intents.push(EditorUiIntent::Command(EditorCommand::DeleteObjects {
                    objects: vector_canvas.selected_objects.clone(),
                }));
                clear_vector_selection(vector_canvas);
                return true;
            }
            if ctrl_down && shift_down && ui.input(|i| i.key_pressed(Key::A)) {
                let objects = collect_canvas_objects(doc, doc_store)
                    .into_iter()
                    .map(|object| object.reference)
                    .collect();
                set_selected_objects(vector_canvas, doc.id, objects);
                return true;
            }
            // Arrow key nudge of all selected objects (1 px / Shift = 10 px).
            let step = if shift_down { 10.0 } else { 1.0 };
            let (dx, dy) = if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                (-step, 0.0)
            } else if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                (step, 0.0)
            } else if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                (0.0, -step)
            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                (0.0, step)
            } else {
                (0.0, 0.0)
            };
            if (dx != 0.0 || dy != 0.0) && !vector_canvas.selected_objects.is_empty() {
                let targets =
                    selected_object_transform_targets(doc, doc_store, vector_canvas, dx, dy);
                if !targets.is_empty() {
                    intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                        targets,
                        gesture_id: Some("object-nudge".to_owned()),
                    }));
                    return true;
                }
            }
        }
        // Delete / Backspace deletes selected Bézier path nodes cleanly.
        if mode == VectorEditMode::Node
            && !vector_canvas.selected_nodes.is_empty()
            && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
        {
            intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Delete,
            ));
            return true;
        }
        // Arrow-key nudge of Bézier nodes (1 px / Shift = 10 px), one Undo step for all nodes.
        if mode == VectorEditMode::Node && !vector_canvas.selected_nodes.is_empty() {
            let step = if shift_down { 10.0 } else { 1.0 };
            let (dx, dy) = if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                (-step, 0.0)
            } else if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                (step, 0.0)
            } else if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                (0.0, -step)
            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                (0.0, step)
            } else {
                (0.0, 0.0)
            };
            if dx != 0.0 || dy != 0.0 {
                let layers = visible_vector_layer_items(doc, doc_store);
                let nodes = nudge_node_targets(&layers, &vector_canvas.selected_nodes, dx, dy);
                if !nodes.is_empty() {
                    intents.push(EditorUiIntent::Command(
                        EditorCommand::MoveVectorPathNodes {
                            nodes,
                            gesture_id: None,
                        },
                    ));
                    return true;
                }
            }
        }
        // Polygon sides for the single selected Polygon object.
        if mode == VectorEditMode::Object
            && let Some(active) = active.as_ref()
            && selected_items.len() == 1
            && let VectorGeometry::Polygon { sides, .. } = selected_items[0].geometry
        {
            let delta = if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                1i32
            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                -1i32
            } else {
                0
            };
            if delta != 0 {
                let mut updated = selected_items[0].clone();
                if let VectorGeometry::Polygon {
                    sides: ref mut s, ..
                } = updated.geometry
                {
                    *s = (sides as i32 + delta).clamp(3, 24) as u32;
                }
                intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
                    layer_id: active.layer_id,
                    item: updated,
                    gesture_id: Some(format!("vec-sides-{}", selected_items[0].id.0)),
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
        let doc_p = screen_to_doc(tf, pos);

        if mode == VectorEditMode::Object {
            let all_selected_are_items = !vector_canvas.selected_objects.is_empty()
                && vector_canvas
                    .selected_objects
                    .iter()
                    .all(|object| matches!(object, EditorObjectRef::VectorItem { .. }));
            // In Select (Object) mode, only the 8 union bounding-box resize handles are active
            // (never parametric shape/path nodes, which belong exclusively to Path Select).
            let hit_bbox_handle: Option<usize> = if all_selected_are_items {
                let sel_bounds: Vec<[f32; 4]> = collect_canvas_objects(doc, doc_store)
                    .into_iter()
                    .filter(|obj| vector_canvas.selected_objects.contains(&obj.reference))
                    .map(|obj| obj.bounds)
                    .collect();
                union_bounds_f32(&sel_bounds).and_then(|b| {
                    let hs = bbox_8_handles_screen(b, 0.0, 0.0, tf);
                    hs.iter().position(|&hp| pos.distance(hp) <= 8.0)
                })
            } else {
                None
            };

            if primary_pressed {
                let additive = vector_canvas.object_mode == super::ObjectSelectMode::Add
                    || shift_down
                    || ctrl_down;
                let subtractive =
                    vector_canvas.object_mode == super::ObjectSelectMode::Subtract || alt_down;

                if let Some(handle_idx) = hit_bbox_handle {
                    let (bases, base_bounds) = selected_canvas_bases(doc, doc_store, vector_canvas);
                    vector_canvas.object_drag = Some(VectorDragState {
                        bases,
                        base_bounds,
                        kind: VectorDragKind::Resize(handle_idx as u8),
                        start_px: doc_p,
                        gesture_id: format!("object-drag-{}", *next_gesture_seq),
                    });
                    *next_gesture_seq = next_gesture_seq.saturating_add(1);
                } else if let Some(hit) = hit_canvas_object(doc, doc_store, doc_p, false) {
                    // Strictly top-down hit testing: always pick the topmost visible object
                    // under the cursor, even when a lower layer is currently selected.
                    let already_selected = vector_canvas.selected_objects.contains(&hit.reference);
                    if already_selected && !additive && !subtractive {
                        if vector_canvas.selected_objects.len() == 1
                            && matches!(hit.reference, EditorObjectRef::Layer { .. })
                        {
                            // Canvas stage owns single layer-object drags (MoveLayer).
                            return true;
                        }
                        let (bases, base_bounds) =
                            selected_canvas_bases(doc, doc_store, vector_canvas);
                        vector_canvas.object_drag = Some(VectorDragState {
                            bases,
                            base_bounds,
                            kind: VectorDragKind::Move,
                            start_px: doc_p,
                            gesture_id: format!("object-drag-{}", *next_gesture_seq),
                        });
                        *next_gesture_seq = next_gesture_seq.saturating_add(1);
                    } else {
                        select_object(vector_canvas, doc.id, hit.reference, additive, subtractive);
                        push_activate_layer_intent(intents, hit.layer_id);
                        if let Some(item) = &hit.item {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::unique("editor_vector_inspector_item_id"),
                                    item.id,
                                )
                            });
                        }
                        // Allow single-motion click-and-drag on a newly picked VectorItem.
                        if !additive && !subtractive && hit.item.is_some() {
                            let (bases, base_bounds) =
                                selected_canvas_bases(doc, doc_store, vector_canvas);
                            vector_canvas.object_drag = Some(VectorDragState {
                                bases,
                                base_bounds,
                                kind: VectorDragKind::Move,
                                start_px: doc_p,
                                gesture_id: format!("object-drag-{}", *next_gesture_seq),
                            });
                            *next_gesture_seq = next_gesture_seq.saturating_add(1);
                        }
                    }
                } else {
                    let p = Pos2::new(doc_p[0], doc_p[1]);
                    vector_canvas.marquee_rect = Some(Rect::from_min_max(p, p));
                }
                return true;
            }

            if let Some(drag) = vector_canvas.object_drag.as_ref() {
                let mut delta = [doc_p[0] - drag.start_px[0], doc_p[1] - drag.start_px[1]];
                let mut snap_lines = Vec::new();
                if matches!(drag.kind, VectorDragKind::Move) {
                    let exclude_layer = if drag.bases.len() == 1
                        && let ObjectDragBase::Layer { layer_id, .. } = drag.bases[0]
                    {
                        Some(layer_id)
                    } else {
                        None
                    };
                    let exclude_items: Vec<(LayerId, VectorItemId)> = drag
                        .bases
                        .iter()
                        .filter_map(|b| match b {
                            ObjectDragBase::VectorItem {
                                layer_id, item_id, ..
                            } => Some((*layer_id, *item_id)),
                            _ => None,
                        })
                        .collect();
                    let moved_rect = [
                        drag.base_bounds[0] + delta[0],
                        drag.base_bounds[1] + delta[1],
                        drag.base_bounds[2] + delta[0],
                        drag.base_bounds[3] + delta[1],
                    ];
                    let (sdx, sdy, lines) = super::canvas_stage::compute_rect_snap_f32(
                        state,
                        doc,
                        doc_store,
                        moved_rect,
                        exclude_layer,
                        &exclude_items,
                        tf.effective_scale,
                        alt_down,
                    );
                    delta[0] += sdx;
                    delta[1] += sdy;
                    snap_lines = lines;
                    vector_canvas.active_distance_guides =
                        super::canvas_stage::compute_distance_guides(
                            doc,
                            doc_store,
                            [
                                moved_rect[0] + sdx,
                                moved_rect[1] + sdy,
                                moved_rect[2] + sdx,
                                moved_rect[3] + sdy,
                            ],
                            exclude_layer,
                            &exclude_items,
                        );
                }
                vector_canvas.active_snaps = snap_lines;
                let targets: Vec<ObjectTransformTarget> = match drag.kind {
                    VectorDragKind::Move => drag
                        .bases
                        .iter()
                        .map(|base| match base {
                            ObjectDragBase::Layer {
                                layer_id,
                                offset_x,
                                offset_y,
                            } => ObjectTransformTarget::Layer {
                                layer_id: *layer_id,
                                offset_x: offset_x.saturating_add(delta[0].round() as i32),
                                offset_y: offset_y.saturating_add(delta[1].round() as i32),
                            },
                            ObjectDragBase::VectorItem {
                                layer_id,
                                item_id,
                                transform,
                            } => {
                                let mut t = *transform;
                                t[4] += f64::from(delta[0]);
                                t[5] += f64::from(delta[1]);
                                ObjectTransformTarget::VectorItem {
                                    layer_id: *layer_id,
                                    item_id: *item_id,
                                    transform: t,
                                }
                            }
                        })
                        .collect(),
                    VectorDragKind::Resize(idx) => {
                        let (base_x0, base_y0, base_x1, base_y1) = (
                            drag.base_bounds[0],
                            drag.base_bounds[1],
                            drag.base_bounds[2],
                            drag.base_bounds[3],
                        );
                        let (mut nx0, mut ny0, mut nx1, mut ny1) =
                            (base_x0, base_y0, base_x1, base_y1);
                        let dxf = delta[0];
                        let dyf = delta[1];
                        let affects_left = matches!(idx, 0 | 3 | 7);
                        let affects_right = matches!(idx, 1 | 2 | 5);
                        let affects_top = matches!(idx, 0 | 1 | 4);
                        let affects_bottom = matches!(idx, 2 | 3 | 6);
                        if affects_left {
                            nx0 += dxf;
                        }
                        if affects_right {
                            nx1 += dxf;
                        }
                        if affects_top {
                            ny0 += dyf;
                        }
                        if affects_bottom {
                            ny1 += dyf;
                        }
                        if shift_down {
                            let aspect =
                                (base_x1 - base_x0).max(1.0) / (base_y1 - base_y0).max(1.0);
                            let nw = (nx1 - nx0).max(2.0);
                            let nh = nw / aspect;
                            if affects_top {
                                ny0 = ny1 - nh;
                            } else {
                                ny1 = ny0 + nh;
                            }
                        }
                        let ow = (base_x1 - base_x0).max(1.0);
                        let oh = (base_y1 - base_y0).max(1.0);
                        let sx = f64::from((nx1 - nx0) / ow);
                        let sy = f64::from((ny1 - ny0) / oh);
                        let (ax, ay) = (
                            if affects_left { base_x1 } else { base_x0 },
                            if affects_top { base_y1 } else { base_y0 },
                        );
                        let matrix = [
                            sx,
                            0.0,
                            0.0,
                            sy,
                            f64::from(ax * (1.0 - sx as f32)),
                            f64::from(ay * (1.0 - sy as f32)),
                        ];
                        drag.bases
                            .iter()
                            .filter_map(|base| match base {
                                ObjectDragBase::VectorItem {
                                    layer_id,
                                    item_id,
                                    transform,
                                } => Some(ObjectTransformTarget::VectorItem {
                                    layer_id: *layer_id,
                                    item_id: *item_id,
                                    transform: editor_core::mul_affine_2d(matrix, *transform),
                                }),
                                ObjectDragBase::Layer { .. } => None,
                            })
                            .collect()
                    }
                };
                if !targets.is_empty() {
                    intents.push(EditorUiIntent::Command(EditorCommand::TransformObjects {
                        targets,
                        gesture_id: Some(drag.gesture_id.clone()),
                    }));
                }
            } else if let Some(marquee) = vector_canvas.marquee_rect.as_mut() {
                *marquee = Rect::from_two_pos(
                    Pos2::new(marquee.min.x, marquee.min.y),
                    Pos2::new(doc_p[0], doc_p[1]),
                );
            }
        } else if mode == VectorEditMode::Node && primary_pressed {
            let layers = visible_vector_layer_items(doc, doc_store);
            if let Some(hit) = hit_canvas_path_node(&layers, tf, pos) {
                let additive = vector_canvas.object_mode == super::ObjectSelectMode::Add
                    || shift_down
                    || ctrl_down;
                let subtractive =
                    vector_canvas.object_mode == super::ObjectSelectMode::Subtract || alt_down;
                // Double-click toggles Corner <-> Smooth; Alt is reserved for subtracting nodes.
                let double_click = ui.input(|i| {
                    i.pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                });
                if double_click && hit.node.slot == 0 && hit.node.cmd_idx > 0 {
                    let mut toggled = hit.item.clone();
                    if toggle_path_anchor_smooth(&mut toggled, hit.node.cmd_idx) {
                        intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
                            layer_id: hit.layer_id,
                            item: toggled,
                            gesture_id: None,
                        }));
                    }
                    return true;
                }
                select_path_node(vector_canvas, doc.id, hit.node, additive, subtractive);
                if subtractive {
                    return true;
                }
                push_activate_layer_intent(intents, hit.layer_id);
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        egui::Id::unique("editor_vector_inspector_item_id"),
                        hit.item.id,
                    )
                });
                let bases = build_node_drag_bases(&layers, &vector_canvas.selected_nodes);
                if !bases.is_empty() {
                    *next_gesture_seq = next_gesture_seq.saturating_add(1);
                    vector_canvas.node_drag = Some(PathNodeDragState {
                        bases,
                        start_px: doc_p,
                        gesture_id: format!("node-drag-{}", *next_gesture_seq),
                    });
                }
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
                return true;
            }
            // Legacy convenience: Shift+Click on a segment inserts a new anchor on the
            // topmost path under the pointer.
            if shift_down {
                for layer in &layers {
                    for item in layer.items.iter().rev() {
                        if let Some(inserted) =
                            try_insert_path_anchor_at(item, layer.off_x, layer.off_y, tf, pos)
                        {
                            intents.push(EditorUiIntent::Command(
                                EditorCommand::UpdateVectorItem {
                                    layer_id: layer.layer_id,
                                    item: inserted,
                                    gesture_id: None,
                                },
                            ));
                            return true;
                        }
                    }
                }
            }
            // Parametric shapes keep their smart handles in Path Select mode.
            if let Some((layer, base_item, kind)) = layers.iter().find_map(|layer| {
                layer.items.iter().rev().find_map(|item| {
                    hit_test_parametric_handles(item, layer.off_x, layer.off_y, tf, pos)
                        .map(|(_, kind)| (layer, item.clone(), kind))
                })
            }) {
                ui.ctx().set_cursor_icon(drag_cursor(&kind));
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        egui::Id::unique("editor_vector_inspector_item_id"),
                        base_item.id,
                    )
                });
                *next_gesture_seq = next_gesture_seq.saturating_add(1);
                vector_canvas.path_drag = Some(PathSelectDragState {
                    layer_id: layer.layer_id,
                    layer_offset: [layer.off_x, layer.off_y],
                    base_item,
                    kind,
                    start_px: doc_p,
                    gesture_id: format!("vec-edit-{}", *next_gesture_seq),
                });
                return true;
            }
            if let Some(hit) = hit_canvas_object(doc, doc_store, doc_p, true) {
                if !shift_down && !ctrl_down && !alt_down {
                    clear_path_node_selection(vector_canvas);
                }
                select_object(
                    vector_canvas,
                    doc.id,
                    hit.reference,
                    shift_down || ctrl_down,
                    alt_down,
                );
                push_activate_layer_intent(intents, hit.layer_id);
            } else {
                let p = Pos2::new(doc_p[0], doc_p[1]);
                vector_canvas.node_marquee_rect = Some((p, Rect::from_min_max(p, p)));
            }
            return true;
        }
    }

    if (primary_down || primary_released)
        && let Some(pos) = hover_pos
        && let Some((origin, marquee)) = vector_canvas.node_marquee_rect.as_mut()
    {
        let [x, y] = screen_to_doc(tf, pos);
        *marquee = Rect::from_two_pos(*origin, Pos2::new(x, y));
    }

    if (primary_down || primary_released)
        && let Some(drag) = vector_canvas.node_drag.as_ref()
        && let Some(pos) = hover_pos
    {
        let mut doc_p = screen_to_doc(tf, pos);
        if let Some(primary) = drag.bases.first() {
            let exclude_items: Vec<(LayerId, VectorItemId)> = drag
                .bases
                .iter()
                .map(|b| (b.node.layer_id, b.node.item_id))
                .collect();
            let mut extra_x = Vec::new();
            let mut extra_y = Vec::new();
            let layers = visible_vector_layer_items(doc, doc_store);
            for visual in collect_path_node_visuals(&layers, tf) {
                if visual.node.slot == 0 && !drag.bases.iter().any(|b| b.node == visual.node) {
                    let vp = screen_to_doc(tf, visual.screen);
                    extra_x.push(vp[0]);
                    extra_y.push(vp[1]);
                }
            }
            let base_doc = editor_core::apply_affine_point(
                primary.transform,
                [f64::from(primary.local[0]), f64::from(primary.local[1])],
            );
            let tentative_pt = [
                base_doc[0] as f32 + (doc_p[0] - drag.start_px[0]),
                base_doc[1] as f32 + (doc_p[1] - drag.start_px[1]),
            ];
            let (sdx, sdy, lines) = super::canvas_stage::compute_point_snap_f32(
                state,
                doc,
                doc_store,
                tentative_pt,
                None,
                &exclude_items,
                &extra_x,
                &extra_y,
                tf.effective_scale,
                alt_down,
            );
            doc_p[0] += sdx;
            doc_p[1] += sdy;
            vector_canvas.active_snaps = lines;
        }
        let nodes = node_targets_from_drag(drag, doc_p);
        if !nodes.is_empty() {
            intents.push(EditorUiIntent::Command(
                EditorCommand::MoveVectorPathNodes {
                    nodes,
                    gesture_id: Some(drag.gesture_id.clone()),
                },
            ));
        }
    }

    if primary_down
        && let Some(drag) = vector_canvas.path_drag.as_ref()
        && let Some(pos) = hover_pos
    {
        let mut doc_p = screen_to_doc(tf, pos);
        let [off_x, off_y] = drag.layer_offset;
        if matches!(drag.kind, PathDragKind::LineEndpoint { .. }) {
            let (sdx, sdy, lines) = super::canvas_stage::compute_point_snap_f32(
                state,
                doc,
                doc_store,
                doc_p,
                None,
                &[(drag.layer_id, drag.base_item.id)],
                &[],
                &[],
                tf.effective_scale,
                alt_down,
            );
            doc_p[0] += sdx;
            doc_p[1] += sdy;
            vector_canvas.active_snaps = lines;
        }
        let updated = apply_path_select_drag(drag, doc_p, off_x, off_y, shift_down, alt_down);
        intents.push(EditorUiIntent::Command(EditorCommand::UpdateVectorItem {
            layer_id: drag.layer_id,
            item: updated,
            gesture_id: Some(drag.gesture_id.clone()),
        }));
    }

    if primary_released {
        if let Some((_, marquee)) = vector_canvas.node_marquee_rect.take() {
            let additive = vector_canvas.object_mode == super::ObjectSelectMode::Add
                || shift_down
                || ctrl_down;
            let subtractive =
                vector_canvas.object_mode == super::ObjectSelectMode::Subtract || alt_down;
            let layers = visible_vector_layer_items(doc, doc_store);
            let hits: Vec<VectorPathNodeRef> = collect_path_node_visuals(&layers, tf)
                .into_iter()
                .filter(|visual| visual.node.slot == 0)
                .filter(|visual| {
                    let p = screen_to_doc(tf, visual.screen);
                    marquee.contains(Pos2::new(p[0], p[1]))
                })
                .map(|visual| visual.node)
                .collect();
            let mut nodes = if additive || subtractive {
                vector_canvas.selected_nodes.clone()
            } else {
                Vec::new()
            };
            if subtractive {
                nodes.retain(|node| !hits.contains(node));
            } else {
                for node in hits {
                    if !nodes.contains(&node) {
                        nodes.push(node);
                    }
                }
            }
            if marquee.width() < 1.0 && marquee.height() < 1.0 && !additive && !subtractive {
                clear_path_node_selection(vector_canvas);
            } else {
                set_selected_path_nodes(vector_canvas, doc.id, nodes);
            }
        }
        vector_canvas.node_drag = None;
        if let Some(marquee) = vector_canvas.marquee_rect.take() {
            let additive = vector_canvas.object_mode == super::ObjectSelectMode::Add || shift_down;
            let mut objects: Vec<EditorObjectRef> = if additive {
                vector_canvas.selected_objects.clone()
            } else {
                Vec::new()
            };
            for object in collect_canvas_objects(doc, doc_store) {
                let [x0, y0, x1, y1] = object.bounds;
                if Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)).intersects(marquee)
                    && !objects.contains(&object.reference)
                {
                    objects.push(object.reference);
                }
            }
            if marquee.width() < 1.0 && marquee.height() < 1.0 && !additive {
                clear_vector_selection(vector_canvas);
            } else {
                set_selected_objects(vector_canvas, doc.id, objects);
            }
        }
        vector_canvas.object_drag = None;
        vector_canvas.path_drag = None;
    }
    if !primary_down {
        vector_canvas.object_drag = None;
        vector_canvas.path_drag = None;
        vector_canvas.node_drag = None;
        vector_canvas.node_marquee_rect = None;
    }
    true
}

/// All selectable anchor nodes (slot 0) across visible, editable Vector Layers.
pub fn collect_path_anchor_refs(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
) -> Vec<VectorPathNodeRef> {
    visible_vector_layer_items(doc, doc_store)
        .into_iter()
        .flat_map(|active| {
            active
                .items
                .into_iter()
                .filter(|item| item.visible)
                .map(move |item| {
                    let commands = geometry_path_commands(&item.geometry);
                    let closing_alias = closing_anchor_alias(&commands);
                    commands
                        .iter()
                        .enumerate()
                        .filter(|(index, cmd)| {
                            closing_alias != Some(*index) && node_local_position(cmd, 0).is_some()
                        })
                        .map(move |(ci, _)| VectorPathNodeRef {
                            layer_id: active.layer_id,
                            item_id: item.id,
                            cmd_idx: ci,
                            slot: 0,
                        })
                        .collect::<Vec<_>>()
                })
        })
        .flatten()
        .collect()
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
    transform_preview: Option<&TextureHandle>,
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
                if shape_opts.stroke_enabled && shape_opts.stroke_width_px > 0.0 {
                    let [sr, sg, sb, sa] = state.bg_color;
                    let sw = (shape_opts.stroke_width_px * tf.effective_scale).clamp(1.0, 256.0);
                    stage_painter.add(egui::Shape::line(
                        pts.clone(),
                        Stroke::new(sw, Color32::from_rgba_unmultiplied(sr, sg, sb, sa)),
                    ));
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
            // Highlight close-path snap ring around start anchor when cursor snaps to it
            if idx == 0
                && !pen_draft.closed
                && pen_draft.anchors.len() >= 3
                && let Some(cur) = pen_draft.cursor_px
                && (cur[0] - a.pos[0]).hypot(cur[1] - a.pos[1]) < 1.0
            {
                stage_painter.circle_stroke(p, 9.0, Stroke::new(2.0, accent));
            }
        }
    }

    // 3. Path Select overlays (path outlines, parametric handles, and Bézier anchor/tangent nodes)
    //    — shown ONLY when Path Select (Shift+P) is active, never during Object Select (V).
    if state.active_tool == EditorTool::PathSelect {
        let layers = visible_vector_layer_items(doc, doc_store);
        for active in &layers {
            for item in &active.items {
                let is_selected =
                    vector_canvas
                        .selected_objects
                        .contains(&EditorObjectRef::VectorItem {
                            layer_id: active.layer_id,
                            item_id: item.id,
                        });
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
                            .map(|&[x, y]| {
                                doc_to_screen(tf, x as f32 + active.off_x, y as f32 + active.off_y)
                            })
                            .collect();
                        if sp.closed && pts.len() >= 3 {
                            pts.push(pts[0]);
                        }
                        stage_painter.add(egui::Shape::line(pts, Stroke::new(1.2, outline_col)));
                    }
                }
                if is_selected {
                    paint_parametric_handles(
                        stage_painter,
                        item,
                        active.off_x,
                        active.off_y,
                        tf,
                        accent,
                    );
                }
                let commands = geometry_path_commands(&item.geometry);
                let closing_alias = closing_anchor_alias(&commands);
                let item_nodes = selected_nodes_for_item(vector_canvas, active.layer_id, item.id);
                for (ci, cmd) in commands.iter().enumerate() {
                    let screen = |p: [f32; 2]| -> Pos2 {
                        let tp = editor_core::apply_affine_point(
                            item.transform,
                            [f64::from(p[0]), f64::from(p[1])],
                        );
                        doc_to_screen(tf, tp[0] as f32 + active.off_x, tp[1] as f32 + active.off_y)
                    };
                    let is_node_selected =
                        |slot: u8| item_nodes.iter().any(|n| n.cmd_idx == ci && n.slot == slot);
                    match *cmd {
                        VectorPathCommand::MoveTo { x, y } | VectorPathCommand::LineTo { x, y } => {
                            let p = screen([x, y]);
                            paint_path_anchor(stage_painter, p, is_node_selected(0), accent);
                        }
                        VectorPathCommand::CubicTo {
                            cx1,
                            cy1,
                            cx2,
                            cy2,
                            x,
                            y,
                        } => {
                            let p_ep = screen([x, y]);
                            let p_c1 = screen([cx1, cy1]);
                            let p_c2 = screen([cx2, cy2]);
                            stage_painter.line_segment(
                                [p_ep, p_c2],
                                Stroke::new(1.0, accent.gamma_multiply(0.8)),
                            );
                            paint_path_tangent(stage_painter, p_c1, is_node_selected(1), accent);
                            paint_path_tangent(stage_painter, p_c2, is_node_selected(2), accent);
                            if closing_alias != Some(ci) {
                                paint_path_anchor(stage_painter, p_ep, is_node_selected(0), accent);
                            }
                        }
                        VectorPathCommand::Close => {}
                    }
                }
            }
        }
        if let Some((_, marquee)) = vector_canvas.node_marquee_rect {
            stage_painter.rect_stroke(
                Rect::from_two_pos(
                    doc_to_screen(tf, marquee.min.x, marquee.min.y),
                    doc_to_screen(tf, marquee.max.x, marquee.max.y),
                ),
                0.0,
                Stroke::new(1.0, accent),
                egui::StrokeKind::Middle,
            );
        }
    }

    // Object Select (V): clean union bounding box across all selected objects (Raster, Text,
    // Vector, single or multi-layer) — never shows path/shape nodes.
    if state.active_tool == EditorTool::ObjectSelect && !vector_canvas.selected_objects.is_empty() {
        let sel_objects: Vec<CanvasObject> = collect_canvas_objects(doc, doc_store)
            .into_iter()
            .filter(|obj| vector_canvas.selected_objects.contains(&obj.reference))
            .collect();
        let sel_bounds: Vec<[f32; 4]> = sel_objects.iter().map(|obj| obj.bounds).collect();
        if let Some(b) = union_bounds_f32(&sel_bounds) {
            let hs = bbox_8_handles_screen(b, 0.0, 0.0, tf);
            let bbox_rect = Rect::from_two_pos(hs[0], hs[2]);
            stage_painter.rect_stroke(
                bbox_rect,
                0.0,
                Stroke::new(1.2, accent),
                egui::StrokeKind::Middle,
            );
            let all_selected_are_items = !sel_objects.is_empty()
                && sel_objects
                    .iter()
                    .all(|obj| matches!(obj.reference, EditorObjectRef::VectorItem { .. }));
            if all_selected_are_items {
                for (i, &p) in hs.iter().enumerate() {
                    let sz = if i < 4 { 7.5 } else { 6.5 };
                    let r = Rect::from_center_size(p, Vec2::splat(sz));
                    stage_painter.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
                    stage_painter.rect_stroke(
                        r,
                        CornerRadius::same(1),
                        Stroke::new(1.4, accent),
                        egui::StrokeKind::Middle,
                    );
                }
            }
        }
    }
    if state.active_tool == EditorTool::ObjectSelect
        && let Some(marquee) = vector_canvas.marquee_rect
    {
        let sr = Rect::from_two_pos(
            doc_to_screen(tf, marquee.min.x, marquee.min.y),
            doc_to_screen(tf, marquee.max.x, marquee.max.y),
        );
        stage_painter.rect_filled(sr, 0.0, accent.gamma_multiply(0.08));
        stage_painter.rect_stroke(sr, 0.0, Stroke::new(1.0, accent), egui::StrokeKind::Middle);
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

        // Live transform preview: map the source region through the compiled transform
        // (subdivided 12×12 projective grid for Homography so Distort/Perspective have zero diagonal crease).
        if let Some(texture) = transform_preview
            && let Ok(compiled) = editor_core::CompiledTransform::compile(&sess.to_transform_spec())
        {
            let grid_n: usize = if sess.use_homography { 12 } else { 1 };
            let stride = grid_n + 1;
            let [x0, y0, x1, y1] = sess.src_rect;
            let w = x1 - x0;
            let h = y1 - y0;
            let mut mesh = Mesh::default();
            let mut valid = true;
            for iy in 0..=grid_n {
                let v = iy as f64 / grid_n as f64;
                let sy = y0 + v * h;
                for ix in 0..=grid_n {
                    let u = ix as f64 / grid_n as f64;
                    let sx = x0 + u * w;
                    let Some(dst) = compiled.forward(sx, sy) else {
                        valid = false;
                        break;
                    };
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: doc_to_screen(tf, dst[0] as f32, dst[1] as f32),
                        uv: Pos2::new(u as f32, v as f32),
                        color: Color32::WHITE,
                    });
                }
                if !valid {
                    break;
                }
            }
            if valid {
                for iy in 0..grid_n {
                    for ix in 0..grid_n {
                        let tl = (iy * stride + ix) as u32;
                        let tr = tl + 1;
                        let bl = ((iy + 1) * stride + ix) as u32;
                        let br = bl + 1;
                        mesh.add_triangle(tl, tr, br);
                        mesh.add_triangle(tl, br, bl);
                    }
                }
                mesh.texture_id = texture.id();
                stage_painter.add(egui::Shape::mesh(mesh));
            }
        }

        // Subtle translucent tint inside quad
        stage_painter.add(egui::Shape::convex_polygon(
            sc.to_vec(),
            accent.gamma_multiply(0.05),
            Stroke::NONE,
        ));

        if sess.mode == TransformMode::Warp {
            // Paint 4×4 Bicubic Bézier Warp mesh (4 horizontal + 4 vertical curved grid lines)
            const SAMPLES: usize = 24;
            for line_idx in 0..4 {
                let t_fixed = line_idx as f64 / 3.0;
                let is_border = line_idx == 0 || line_idx == 3;
                let stroke = if is_border {
                    Stroke::new(1.5, accent)
                } else {
                    Stroke::new(1.0, accent.gamma_multiply(0.55))
                };
                let h_pts: Vec<Pos2> = (0..=SAMPLES)
                    .map(|k| {
                        let u = k as f64 / SAMPLES as f64;
                        let p = editor_core::eval_bicubic_mesh(&sess.warp_grid, u, t_fixed);
                        doc_to_screen(tf, p[0] as f32, p[1] as f32)
                    })
                    .collect();
                stage_painter.add(egui::Shape::line(h_pts, stroke));

                let v_pts: Vec<Pos2> = (0..=SAMPLES)
                    .map(|k| {
                        let v = k as f64 / SAMPLES as f64;
                        let p = editor_core::eval_bicubic_mesh(&sess.warp_grid, t_fixed, v);
                        doc_to_screen(tf, p[0] as f32, p[1] as f32)
                    })
                    .collect();
                stage_painter.add(egui::Shape::line(v_pts, stroke));
            }
            // Paint 16 draggable control handles (4 corner squares + 12 interior/edge circles)
            for (i, pt) in sess.warp_grid.iter().enumerate() {
                let sp = doc_to_screen(tf, pt[0] as f32, pt[1] as f32);
                let active = sess.active_handle == Some(TransformHandle::WarpPoint(i));
                let is_corner = matches!(i, 0 | 3 | 12 | 15);
                if is_corner {
                    let r = Rect::from_center_size(sp, Vec2::splat(if active { 9.0 } else { 8.0 }));
                    stage_painter.rect_filled(
                        r,
                        CornerRadius::same(1),
                        if active { accent } else { Color32::WHITE },
                    );
                    stage_painter.rect_stroke(
                        r,
                        CornerRadius::same(1),
                        Stroke::new(1.5, accent),
                        egui::StrokeKind::Middle,
                    );
                } else {
                    let rad = if active { 4.5 } else { 3.5 };
                    stage_painter.circle_filled(
                        sp,
                        rad,
                        if active { accent } else { Color32::WHITE },
                    );
                    stage_painter.circle_stroke(sp, rad, Stroke::new(1.3, accent));
                }
            }
            return;
        }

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

        // Mode-appropriate handles (corners / edges / pivot)
        if !matches!(sess.mode, TransformMode::Rotate | TransformMode::Skew) {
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
        }
        if !matches!(
            sess.mode,
            TransformMode::Rotate | TransformMode::Perspective
        ) {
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
        }

        // Pivot / Reference point crosshair (affine modes)
        if !sess.use_homography {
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

fn paint_path_anchor(painter: &egui::Painter, p: Pos2, selected: bool, accent: Color32) {
    let r = Rect::from_center_size(p, Vec2::splat(if selected { 9.0 } else { 7.0 }));
    painter.rect_filled(
        r,
        CornerRadius::same(1),
        if selected { accent } else { Color32::WHITE },
    );
    painter.rect_stroke(
        r,
        CornerRadius::same(1),
        Stroke::new(1.5, accent),
        egui::StrokeKind::Middle,
    );
}

fn paint_path_tangent(painter: &egui::Painter, p: Pos2, selected: bool, accent: Color32) {
    painter.circle_filled(
        p,
        if selected { 4.2 } else { 3.0 },
        if selected { accent } else { Color32::WHITE },
    );
    painter.circle_stroke(p, 3.0, Stroke::new(1.0, accent));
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

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn item(id: u64) -> VectorItem {
        VectorItem {
            id: VectorItemId(id),
            geometry: VectorGeometry::Rect {
                x: id as f32 * 10.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
                corner_radius: 0.0,
            },
            fill_rgba: None,
            fill_rule: VectorFillRule::NonZero,
            stroke: None,
            transform: IDENTITY_AFFINE_2D,
            ..Default::default()
        }
    }

    #[test]
    fn vector_selection_toggle_all_and_clear() {
        let mut canvas = VectorCanvasState::default();
        let id = editor_protocol::DocumentId(1);
        let layer = LayerId(2);
        set_selected_vector_items(&mut canvas, id, layer, vec![VectorItemId(1)]);
        select_object(
            &mut canvas,
            id,
            EditorObjectRef::VectorItem {
                layer_id: layer,
                item_id: VectorItemId(2),
            },
            true,
            false,
        );
        select_object(
            &mut canvas,
            id,
            EditorObjectRef::VectorItem {
                layer_id: layer,
                item_id: VectorItemId(1),
            },
            true,
            false,
        );
        assert_eq!(
            selected_vector_refs(&canvas),
            vec![(layer, VectorItemId(2))]
        );
        set_selected_vector_items(
            &mut canvas,
            id,
            layer,
            vec![VectorItemId(1), VectorItemId(1), VectorItemId(2)],
        );
        assert_eq!(
            selected_vector_refs(&canvas),
            vec![(layer, VectorItemId(1)), (layer, VectorItemId(2))]
        );
        clear_vector_selection(&mut canvas);
        assert!(canvas.selected_objects.is_empty());
    }

    #[test]
    fn union_of_item_bounds_tracks_all_selected_items() {
        let items = [item(1), item(3)];
        let bounds: Vec<[f32; 4]> = items.iter().filter_map(vector_item_bounds).collect();
        assert_eq!(union_bounds_f32(&bounds), Some([10.0, 0.0, 50.0, 20.0]));
    }
}
