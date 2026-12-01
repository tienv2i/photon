//! App-local central image canvas stage supporting Single page, Manga Dual Spread,
//! and Manhwa Continuous Vertical Strip modes on `comp-egui-viewport` & `comp-egui-kit`.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use comp_egui_kit::{
    BannerKind, EmptyStateSpec, Icon, active_palette, edge_nav_button, empty_state,
    paint_alpha_checkerboard, paint_drop_overlay, status_banner,
};
use comp_egui_viewport::{
    EDGE_NAV_ZONE_WIDTH, GenerationTextureCache, ManhwaFitKind, OVERVIEW_TEXTURE_OPTIONS,
    PaddedTileUpload, SemanticCollector, TiledPaintCtx, TiledViewportPool, VIEWPORT_TILE_SIZE_PX,
    ViewportSemanticNode, compute_dual_page_rects, compute_edge_nav_overlap,
    compute_manhwa_strip_layout, compute_safe_fit_rect, compute_scroll_zoom_factor,
    compute_viewport_transform_dpi, manhwa_index_at_y, paint_image_in_canvas_with_bg_fit_rect,
    paint_transformed_texture_rect, raw_wheel_scroll_y, rotated_visual_size,
    rotation_deg_to_quarters,
};
use comp_image::{ColorAdjustLut, extract_padded_tile_rgba8};
use egui::{
    Align, Align2, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Pos2, Rect, ScrollArea,
    Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2, scroll_area::ScrollSource,
};
use viewer_core::{ActiveDecodedFrame, SharedReaderHub};
use viewer_protocol::{
    LoadStatus, ManhwaFitMode, ViewerCommand, ViewerState, ViewerViewMode, ViewportDiagnostics,
    dual_spread_slots,
};

use super::ViewerUiIntent;
use super::quick_edit_preview::{QuickEditPreviewCache, QuickEditPreviewCtx};
use super::region_mapper::{MIN_REGION_EDGE_PT, RegionMapper};

const MAX_READER_GPU_TEXTURES: usize = 16;

#[derive(Default)]
pub struct ReaderTextureCache {
    epoch: u64,
    textures: HashMap<(u64, u64, bool), TextureHandle>,
    order: VecDeque<(u64, u64, bool)>,
    upload_count: u64,
}

impl ReaderTextureCache {
    pub fn clear(&mut self) {
        self.textures.clear();
        self.order.clear();
    }

    pub fn sync_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.clear();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_or_upload_frame(
        &mut self,
        ctx: &egui::Context,
        item_id: u64,
        frame: &ActiveDecodedFrame,
        color_lut: Option<&ColorAdjustLut>,
        color_revision: u64,
        filter: egui::TextureFilter,
        tag_prefix: &str,
    ) -> &TextureHandle {
        let color_key = if color_lut.is_some() {
            color_revision.max(1)
        } else {
            0
        };
        let is_nearest = filter == egui::TextureFilter::Nearest;
        let key = (item_id, color_key, is_nearest);
        if !self.textures.contains_key(&key) {
            let (w, h) = (
                frame.image.overview_width.max(1),
                frame.image.overview_height.max(1),
            );
            let raw_slice: &[u8] = &frame.image.rgba8;
            let pixels: Cow<'_, [u8]> = if let Some(lut) = color_lut {
                Cow::Owned(lut.apply_rgba8_to_vec(raw_slice))
            } else {
                Cow::Borrowed(raw_slice)
            };
            let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels);
            let name = format!("{tag_prefix}-{item_id}-{color_key}-{is_nearest}");
            let opts = if is_nearest {
                egui::TextureOptions::NEAREST
            } else {
                OVERVIEW_TEXTURE_OPTIONS
            };
            let handle = ctx.load_texture(name, img, opts);
            while self.textures.len() >= MAX_READER_GPU_TEXTURES {
                if let Some(old_k) = self.order.pop_front() {
                    self.textures.remove(&old_k);
                } else {
                    break;
                }
            }
            self.textures.insert(key, handle);
            self.order.push_back(key);
            self.upload_count += 1;
        }
        self.textures.get(&key).expect("reader texture inserted")
    }
}

pub struct CanvasStageCtx<'a> {
    pub state: &'a ViewerState,
    pub active_frame: Option<&'a ActiveDecodedFrame>,
    pub reader_hub: &'a SharedReaderHub,
    pub reader_tex_cache: &'a mut ReaderTextureCache,
    pub manhwa_scroll_to_idx: &'a mut Option<usize>,
    pub hovering_drop_files: usize,
    pub tex_cache: &'a mut GenerationTextureCache,
    pub tiled_pool: &'a mut TiledViewportPool,
    pub gl_max_texture_side: u32,
    pub defer_tile_uploads: bool,
    pub block_canvas_pointer: bool,
    pub fit_top_inset_pt: f32,
    pub fit_bottom_inset_pt: f32,
    pub edge_nav_max_bottom_y: Option<f32>,
    pub prev_effective_pixel_scale: f32,
    pub prev_rendered_generation: u64,
    pub color_lut: Option<&'a ColorAdjustLut>,
    pub color_revision: u64,
    pub viewport_bg: egui::Color32,
    pub viewport_checkerboard: bool,
    pub aa_filter: egui::TextureFilter,
    /// Committed Quick Edit preview (non-destructive Apply/Undo/Redo).
    pub quick_edit_preview: &'a mut QuickEditPreviewCache,
    /// `true` when Quick Edit's Crop tab is active (left-drag draws crop; Space/Middle-drag pans).
    pub crop_mode_active: bool,
    /// `true` when OCR & Translate panel is active (`!ocr_pointer_mode` draws OCR frame; `Space`/Middle pans).
    pub ocr_mode_active: bool,
    /// `true` when user switched OCR sidebar to Pointer mode (left-drag pans, clicks select region boxes).
    pub ocr_pointer_mode: bool,
    /// Effective OCR/Translate config (for preferred plugin/model/languages when committing a drag).
    pub ocr_config: &'a viewer_protocol::RegionOcrConfig,
    /// Active plugin manifest parameters for OCR/Translate.
    pub ocr_params: &'a std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ManhwaScrollMetrics {
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub programmatic_jump: bool,
}

pub struct CanvasStageOutcome {
    pub painted_generation: u64,
    pub pending_more_tiles: bool,
    pub active_image_rect: Option<Rect>,
    pub effective_pixel_scale: f32,
    pub diagnostics: ViewportDiagnostics,
    /// Mapper for the painted single page (used by the region tool overlay/hit-testing).
    pub page_transform: Option<RegionMapper>,
    /// Marquee drag in progress (canvas points), already resolved against pan priority.
    pub region_drag: Option<(Pos2, Pos2)>,
    /// Quick Edit crop drag in progress (`(origin, current, just_started)`), resolved against pan priority.
    pub crop_drag: Option<(Pos2, Pos2, bool)>,
    /// Pointer position hovering over the canvas in Crop mode (for handle cursor feedback).
    pub crop_hover_pos: Option<Pos2>,
    /// Current vertical scroll metrics when rendering in Manhwa strip mode.
    pub manhwa_scroll: Option<ManhwaScrollMetrics>,
}

pub fn render_canvas_stage(
    ui: &mut Ui,
    stage: CanvasStageCtx<'_>,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ViewerUiIntent>,
) -> CanvasStageOutcome {
    let CanvasStageCtx {
        state,
        active_frame,
        reader_hub,
        reader_tex_cache,
        manhwa_scroll_to_idx,
        hovering_drop_files,
        tex_cache,
        tiled_pool,
        gl_max_texture_side,
        defer_tile_uploads,
        block_canvas_pointer,
        fit_top_inset_pt,
        fit_bottom_inset_pt,
        edge_nav_max_bottom_y,
        prev_effective_pixel_scale,
        prev_rendered_generation,
        color_lut,
        color_revision,
        viewport_bg,
        viewport_checkerboard,
        aa_filter,
        quick_edit_preview,
        crop_mode_active,
        ocr_mode_active,
        ocr_pointer_mode,
        ocr_config,
        ocr_params,
    } = stage;
    let ctx = ui.ctx().clone();
    let pal = active_palette(&ctx);
    reader_tex_cache.sync_epoch(state.collection_epoch);

    let mut painted_generation = prev_rendered_generation;
    let mut pending_more_tiles = false;
    let mut effective_pixel_scale_out = prev_effective_pixel_scale;
    let tile_bytes = (VIEWPORT_TILE_SIZE_PX as usize) * (VIEWPORT_TILE_SIZE_PX as usize) * 4;
    let mut diagnostics = ViewportDiagnostics {
        render_tier: match state.load_status {
            LoadStatus::Idle => "idle",
            LoadStatus::Loading => "loading",
            LoadStatus::Ready => match state.view_mode {
                ViewerViewMode::Single => "single_texture",
                ViewerViewMode::Dual => "dual_spread",
                ViewerViewMode::Vertical => "manhwa_strip",
            },
            LoadStatus::Error => "error",
        }
        .to_owned(),
        gl_max_texture_size: gl_max_texture_side,
        tiles_cached_gpu: tiled_pool.cached_count(),
        tiles_gpu_bytes: tiled_pool.cached_count() * tile_bytes,
        tiles_gpu_budget_bytes: tiled_pool.budget_bytes(),
        tiles_uploaded_total: tiled_pool.tiles_uploaded_total(),
        gl_sub_image_reuses: tiled_pool.gl_sub_image_reuses(),
        single_tex_uploads: tex_cache.upload_count() + reader_tex_cache.upload_count,
        ..ViewportDiagnostics::default()
    };

    let mut active_image_rect: Option<Rect> = None;
    let mut page_transform: Option<RegionMapper> = None;
    let mut region_drag: Option<(Pos2, Pos2)> = None;
    let mut crop_drag: Option<(Pos2, Pos2, bool)> = None;
    let mut crop_hover_pos: Option<Pos2> = None;
    let mut manhwa_scroll: Option<ManhwaScrollMetrics> = None;

    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(viewport_bg))
        .show(ui, |ui| {
            let avail = ui.available_size();

            // Vertical Continuous Manhwa Strip uses scrollable viewport directly inside canvas!
            if state.view_mode == ViewerViewMode::Vertical && !state.playlist.is_empty() {
                tex_cache.clear();
                tiled_pool.clear();
                let (canvas_rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                if viewport_checkerboard {
                    paint_alpha_checkerboard(ui.painter(), canvas_rect, 12.0);
                }

                let (ctrl_held, raw_scroll_y, pinch_delta, hover_pos) = ctx.input(|i| {
                    (
                        i.modifiers.ctrl || i.modifiers.mac_cmd,
                        raw_wheel_scroll_y(i),
                        i.zoom_delta(),
                        i.pointer.hover_pos(),
                    )
                });
                let pointer_in_canvas = hover_pos.is_some_and(|p| canvas_rect.contains(p));
                let zoom_input_active = ctrl_held || (pinch_delta - 1.0).abs() > 1e-4;
                if !block_canvas_pointer && pointer_in_canvas {
                    let wheel_y = if ctrl_held { raw_scroll_y } else { 0.0 };
                    if let Some(factor) = compute_scroll_zoom_factor(wheel_y, pinch_delta) {
                        intents.push(ViewerUiIntent::Domain(ViewerCommand::ZoomBy { factor }));
                    }
                }

                let mut dims =
                    reader_hub.dimensions_for_ids(state.collection_epoch, &state.item_ids);
                if let Some(af) = active_frame
                    && let Some(aid) = af.item_id
                    && let Some(pos) = state.item_ids.iter().position(|id| *id == aid)
                {
                    dims[pos] = Some([af.image.width, af.image.height]);
                }

                let fit_kind = match state.manhwa_fit_mode {
                    ManhwaFitMode::Auto => ManhwaFitKind::Auto,
                    ManhwaFitMode::Width => ManhwaFitKind::Width,
                    ManhwaFitMode::Original => ManhwaFitKind::Original,
                };
                let ppp = ctx.pixels_per_point();
                let gap_pt = f32::from(state.manga_page_gap_pt);
                let scroll_bar_margin = 16.0;
                let avail_w = (canvas_rect.width() - scroll_bar_margin * 2.0).max(200.0);
                let (col_w, total_h, slots) =
                    compute_manhwa_strip_layout(avail_w, ppp, &dims, fit_kind, state.zoom, gap_pt);

                let scroll_target = manhwa_scroll_to_idx.take();
                let mut visible_demanded: Vec<u64> = Vec::new();
                let mut center_vis_idx: Option<usize> = None;
                let mut manhwa_context_req: Option<(Pos2, String, u64)> = None;
                let mut manhwa_vis_bounds: Option<Rect> = None;

                let top_pad = fit_top_inset_pt + 2.0;
                let bot_pad = fit_bottom_inset_pt + 2.0;
                let zoom_state_id =
                    egui::Id::unique(("manhwa_zoom_anchor", state.collection_epoch));
                let prev_zoom_state = ctx.data(|d| d.get_temp::<ManhwaZoomState>(zoom_state_id));
                let anchor_y_in_canvas = hover_pos
                    .filter(|p| canvas_rect.contains(*p))
                    .map_or(canvas_rect.height() * 0.5, |p| {
                        (p.y - canvas_rect.top()).clamp(0.0, canvas_rect.height().max(1.0))
                    });
                let mut adjusted_scroll_y: Option<f32> = None;

                let is_trackpad_scroll =
                    ctx.input(|i| i.scroll_source() == Some(egui::MouseWheelSource::Trackpad));
                let base_line_speed = ctx.options(|o| o.input_options.line_scroll_speed);
                let wheel_mult = compute_manhwa_wheel_scroll_multiplier(
                    canvas_rect.height(),
                    base_line_speed,
                    is_trackpad_scroll,
                );

                ui.scope_builder(egui::UiBuilder::new().max_rect(canvas_rect), |ui| {
                    let mut scroll_area = ScrollArea::both()
                        .id_salt(("manhwa_scroll", state.collection_epoch))
                        .auto_shrink([false, false])
                        .wheel_scroll_multiplier(Vec2::new(1.0, wheel_mult))
                        .scroll_source(if block_canvas_pointer {
                            ScrollSource::NONE
                        } else if zoom_input_active {
                            ScrollSource::DRAG
                        } else {
                            ScrollSource::ALL
                        });
                    if !block_canvas_pointer {
                        scroll_area = scroll_area
                            .on_hover_cursor(CursorIcon::Grab)
                            .on_drag_cursor(CursorIcon::Grabbing);
                    }
                    scroll_area.show_viewport(ui, |ui, viewport| {
                        let content_w = canvas_rect.width().max(col_w + 16.0);
                        let (strip_rect, _) = ui.allocate_exact_size(
                            Vec2::new(content_w, total_h + top_pad + bot_pad),
                            Sense::hover(),
                        );

                        if let Some(target_idx) = scroll_target
                            && let Some(slot) = slots.get(target_idx)
                        {
                            let x0 = strip_rect.center().x - slot.width * 0.5;
                            let top_y = if target_idx == 0 {
                                strip_rect.top()
                            } else {
                                strip_rect.top() + top_pad + slot.y_top
                            };
                            let target_r = Rect::from_min_size(
                                Pos2::new(x0, top_y),
                                Vec2::new(slot.width, slot.height),
                            );
                            ui.scroll_to_rect(target_r, Some(Align::TOP));
                        } else if let Some(prev) = prev_zoom_state
                            && (state.zoom - prev.last_zoom).abs() > 1e-4
                            && prev.last_total_h > 1.0
                        {
                            let target_y = compute_manhwa_zoom_scroll_y(
                                prev.last_viewport_min_y,
                                top_pad,
                                prev.last_total_h,
                                total_h,
                                anchor_y_in_canvas,
                            );
                            adjusted_scroll_y = Some(target_y);
                            let target_r = Rect::from_min_size(
                                Pos2::new(
                                    strip_rect.left() + viewport.min.x,
                                    strip_rect.top() + target_y,
                                ),
                                Vec2::new(1.0, canvas_rect.height().max(1.0)),
                            );
                            ui.scroll_to_rect(target_r, Some(Align::TOP));
                        }

                        let vis_min_y = viewport.min.y - top_pad;
                        let vis_max_y = viewport.max.y - top_pad;
                        let max_scroll_y =
                            (total_h + top_pad + bot_pad - canvas_rect.height()).max(0.0);
                        manhwa_scroll = Some(ManhwaScrollMetrics {
                            scroll_y: viewport.min.y,
                            max_scroll_y,
                            programmatic_jump: scroll_target.is_some(),
                        });
                        let overscan_min_y = vis_min_y - 480.0;
                        let overscan_max_y = vis_max_y + 480.0;

                        center_vis_idx =
                            manhwa_index_at_y(&slots, (vis_min_y + vis_max_y) * 0.5, gap_pt);

                        for slot in &slots {
                            let item_id = state
                                .item_ids
                                .get(slot.index)
                                .copied()
                                .unwrap_or(slot.index as u64 + 1);
                            let in_overscan =
                                slot.y_bottom() >= overscan_min_y && slot.y_top <= overscan_max_y;
                            if in_overscan {
                                visible_demanded.push(item_id);
                            }
                            let in_view = slot.y_bottom() >= vis_min_y && slot.y_top <= vis_max_y;
                            if !in_view {
                                continue;
                            }

                            let x0 =
                                (strip_rect.center().x - slot.width * 0.5).max(strip_rect.left());
                            let page_rect = Rect::from_min_size(
                                Pos2::new(x0, strip_rect.top() + top_pad + slot.y_top),
                                Vec2::new(slot.width, slot.height),
                            );
                            // `page_rect` inside ScrollArea is already in screen coordinates.
                            let clipped_page = page_rect.intersect(canvas_rect);
                            if clipped_page.is_positive() {
                                manhwa_vis_bounds = Some(match manhwa_vis_bounds {
                                    Some(acc) => acc.union(clipped_page),
                                    None => clipped_page,
                                });
                            }

                            let page_id = ui.make_persistent_id(("manhwa_page", item_id));
                            let p_resp = ui.interact(page_rect, page_id, Sense::click());
                            if !block_canvas_pointer
                                && p_resp.secondary_clicked()
                                && let Some(pos) = p_resp
                                    .interact_pointer_pos()
                                    .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
                                && let Some(path) = state.playlist.get(slot.index)
                            {
                                manhwa_context_req = Some((pos, path.clone(), item_id));
                            }

                            let frame_opt: Option<&ActiveDecodedFrame> = if let Some(af) =
                                active_frame
                                && af.item_id == Some(item_id)
                            {
                                Some(af)
                            } else {
                                None
                            };
                            let hub_frame = if frame_opt.is_none() {
                                reader_hub.get_frame(state.collection_epoch, item_id)
                            } else {
                                None
                            };
                            let resolved = frame_opt.or(hub_frame.as_deref());

                            if let Some(fd) = resolved {
                                let tex = reader_tex_cache.get_or_upload_frame(
                                    &ctx,
                                    item_id,
                                    fd,
                                    color_lut,
                                    color_revision,
                                    aa_filter,
                                    "manhwa-page",
                                );
                                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                                paint_transformed_texture_rect(
                                    ui.painter(),
                                    canvas_rect,
                                    tex.id(),
                                    page_rect,
                                    uv,
                                    state.flip_h,
                                    state.flip_v,
                                    0,
                                );
                            } else {
                                ui.painter().rect_filled(
                                    page_rect,
                                    CornerRadius::same(4),
                                    pal.bg_elevated,
                                );
                                ui.painter().rect_stroke(
                                    page_rect,
                                    CornerRadius::same(4),
                                    Stroke::new(1.0, pal.border),
                                    StrokeKind::Inside,
                                );
                                ui.painter().text(
                                    page_rect.center(),
                                    Align2::CENTER_CENTER,
                                    format!("Loading page {}...", slot.index + 1),
                                    FontId::proportional(13.0),
                                    pal.text_secondary,
                                );
                            }
                        }
                    });
                });

                reader_hub.set_demanded_items(state.collection_epoch, &visible_demanded);
                let next_zoom_state = ManhwaZoomState {
                    last_zoom: state.zoom,
                    last_total_h: total_h,
                    last_viewport_min_y: adjusted_scroll_y
                        .or_else(|| manhwa_scroll.map(|m| m.scroll_y))
                        .unwrap_or(0.0),
                };
                ctx.data_mut(|d| d.insert_temp(zoom_state_id, next_zoom_state));
                if let Some(c_idx) = center_vis_idx
                    && state.current_index != Some(c_idx)
                {
                    intents.push(ViewerUiIntent::ManhwaVisibleIndexChanged(c_idx));
                }
                if let Some((pos, target_path, tid)) = manhwa_context_req {
                    intents.push(ViewerUiIntent::ContextMenuRequested {
                        pos,
                        target_path: Some(target_path),
                        target_item_id: Some(tid),
                    });
                }
                active_image_rect = manhwa_vis_bounds;
                if let Some(af) = active_frame {
                    diagnostics.image_width = af.image.width;
                    diagnostics.image_height = af.image.height;
                    diagnostics.last_decode_ms = af.decode_ms;
                }
                effective_pixel_scale_out = state.zoom;
                painted_generation = state.content_generation;

                if hovering_drop_files > 0 {
                    paint_drop_overlay(ui, canvas_rect, "Drop image or folder to open");
                }
                semantics.push(ViewportSemanticNode {
                    id: "image-viewport".to_owned(),
                    role: "canvas".to_owned(),
                    label: "Image Viewport (Manhwa Strip)".to_owned(),
                    rect: Some(canvas_rect),
                    enabled: true,
                    selected: false,
                    visible: true,
                    value: Some(format!(
                        "manhwa zoom={:.2} pages={}",
                        state.zoom,
                        state.playlist.len()
                    )),
                });
                return;
            }

            let (canvas_rect, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
            let fit_rect =
                compute_safe_fit_rect(canvas_rect, fit_top_inset_pt, fit_bottom_inset_pt);

            // Pointer priority: in OCR or Crop mode, panning happens ONLY on Middle-drag or
            // Space + drag; default left-drag draws the capture marquee frame.
            let crop_capturing = crop_mode_active
                && state.view_mode == ViewerViewMode::Single
                && !state.region_tool.is_capturing();
            let ocr_capturing = !crop_capturing
                && ((ocr_mode_active && !ocr_pointer_mode) || state.region_tool.is_capturing());
            let tool_capturing = ocr_capturing || crop_capturing;
            let (space_down, middle_down, ptr_delta) = ctx.input(|i| {
                (
                    i.key_down(egui::Key::Space),
                    i.pointer.middle_down(),
                    i.pointer.delta(),
                )
            });
            let pointer_mode = super::region_tool::resolve_pointer(
                tool_capturing,
                middle_down,
                space_down && tool_capturing,
            );
            if !block_canvas_pointer && pointer_mode != super::region_tool::CanvasPointer::Select {
                if tool_capturing && resp.hovered() && !resp.dragged() {
                    ctx.set_cursor_icon(CursorIcon::Grab);
                }
                let pan_delta = if resp.dragged() {
                    resp.drag_delta()
                } else if middle_down
                    && (resp.hovered() || resp.dragged_by(egui::PointerButton::Middle))
                {
                    ptr_delta
                } else {
                    Vec2::ZERO
                };
                if pan_delta.length_sq() > 0.0 {
                    if tool_capturing {
                        ctx.set_cursor_icon(CursorIcon::Grabbing);
                    }
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::PanBy {
                        dx: pan_delta.x,
                        dy: pan_delta.y,
                    }));
                }
            }
            let crop_origin_id = egui::Id::unique("qe_crop_drag_origin");
            if !block_canvas_pointer
                && crop_capturing
                && pointer_mode == super::region_tool::CanvasPointer::Select
            {
                if resp.hovered() {
                    crop_hover_pos = ctx.input(|i| i.pointer.hover_pos());
                }
                let mut just_started = false;
                if resp.drag_started_by(egui::PointerButton::Primary)
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    ctx.data_mut(|d| d.insert_temp(crop_origin_id, pos));
                    just_started = true;
                }
                if resp.dragged_by(egui::PointerButton::Primary)
                    && let Some(current) = resp.interact_pointer_pos()
                {
                    let origin = ctx
                        .data(|d| d.get_temp::<Pos2>(crop_origin_id))
                        .unwrap_or(current);
                    crop_drag = Some((origin, current, just_started));
                } else {
                    ctx.data_mut(|d| d.remove::<Pos2>(crop_origin_id));
                }
            } else {
                ctx.data_mut(|d| d.remove::<Pos2>(crop_origin_id));
            }
            let region_origin_id = egui::Id::unique("ocr_region_drag_origin");
            let mut finished_ocr_drag: Option<(Pos2, Pos2)> = None;
            if !block_canvas_pointer
                && ocr_capturing
                && pointer_mode == super::region_tool::CanvasPointer::Select
            {
                if resp.hovered() && state.load_status == LoadStatus::Ready {
                    ctx.set_cursor_icon(CursorIcon::Crosshair);
                }
                if resp.drag_started_by(egui::PointerButton::Primary)
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    ctx.data_mut(|d| d.insert_temp(region_origin_id, pos));
                }
                if resp.dragged_by(egui::PointerButton::Primary)
                    && let Some(current) = resp.interact_pointer_pos()
                {
                    let origin = ctx
                        .data(|d| d.get_temp::<Pos2>(region_origin_id))
                        .unwrap_or(current);
                    region_drag = Some((origin, current));
                } else if resp.drag_stopped_by(egui::PointerButton::Primary)
                    && let Some(current) = resp.interact_pointer_pos()
                {
                    let origin = ctx
                        .data(|d| d.get_temp::<Pos2>(region_origin_id))
                        .unwrap_or(current);
                    finished_ocr_drag = Some((origin, current));
                    ctx.data_mut(|d| d.remove::<Pos2>(region_origin_id));
                } else {
                    ctx.data_mut(|d| d.remove::<Pos2>(region_origin_id));
                    if resp.clicked() {
                        let clicked_existing = page_transform
                            .as_ref()
                            .zip(resp.interact_pointer_pos())
                            .and_then(|(mapper, click_pos)| {
                                state.region_entries.iter().rev().find(|entry| {
                                    entry.visible
                                        && mapper
                                            .source_rect_to_canvas(
                                                super::region_mapper::SourceRegion {
                                                    x: entry.x,
                                                    y: entry.y,
                                                    width: entry.width,
                                                    height: entry.height,
                                                },
                                            )
                                            .contains(click_pos)
                                })
                            });
                        if let Some(entry) = clicked_existing {
                            intents.push(ViewerUiIntent::Domain(
                                ViewerCommand::SelectRegionEntry {
                                    region_id: entry.region_id.clone(),
                                },
                            ));
                        } else {
                            intents.push(ViewerUiIntent::RegionSelectionTooSmall);
                        }
                    }
                }
            } else {
                ctx.data_mut(|d| d.remove::<Pos2>(region_origin_id));
            }

            if !block_canvas_pointer && resp.hovered() {
                let (raw_scroll_y, pinch_delta) =
                    ctx.input(|i| (raw_wheel_scroll_y(i), i.zoom_delta()));
                if let Some(factor) = compute_scroll_zoom_factor(raw_scroll_y, pinch_delta) {
                    let cmd = if state.fit_to_window {
                        let base = prev_effective_pixel_scale.max(0.01);
                        ViewerCommand::SetZoom {
                            zoom: (base * factor).clamp(0.05, 64.0),
                        }
                    } else {
                        ViewerCommand::ZoomBy { factor }
                    };
                    intents.push(ViewerUiIntent::Domain(cmd));
                }
            }

            // Dual Manga Spread View Mode
            if state.view_mode == ViewerViewMode::Dual && !state.playlist.is_empty() {
                tex_cache.clear();
                tiled_pool.clear();

                let mut dims =
                    reader_hub.dimensions_for_ids(state.collection_epoch, &state.item_ids);
                if let Some(af) = active_frame
                    && let Some(aid) = af.item_id
                    && let Some(pos) = state.item_ids.iter().position(|id| *id == aid)
                {
                    dims[pos] = Some([af.image.width, af.image.height]);
                }
                let (left_idx_opt, right_idx_opt) = dual_spread_slots(
                    state.playlist.len(),
                    &dims,
                    state.current_index,
                    state.manga_cover_separate,
                    state.manga_rtl,
                );

                struct DualPageSlotInfo {
                    item_id: u64,
                    path: String,
                    hub_frame: Option<Arc<ActiveDecodedFrame>>,
                    raw_px: [u32; 2],
                }
                let resolve_idx = |idx: usize| -> Option<DualPageSlotInfo> {
                    let item_id = *state.item_ids.get(idx)?;
                    let path = state.playlist.get(idx)?.clone();
                    if let Some(af) = active_frame
                        && af.item_id == Some(item_id)
                    {
                        let raw_px = [af.image.width, af.image.height];
                        return Some(DualPageSlotInfo {
                            item_id,
                            path,
                            hub_frame: None,
                            raw_px,
                        });
                    }
                    let hub_frame = reader_hub.get_frame(state.collection_epoch, item_id);
                    let raw_px = hub_frame
                        .as_ref()
                        .map(|f| [f.image.width, f.image.height])
                        .or_else(|| dims.get(idx).and_then(|x| *x))
                        .unwrap_or([800, 1200]);
                    Some(DualPageSlotInfo {
                        item_id,
                        path,
                        hub_frame,
                        raw_px,
                    })
                };

                let left_info = left_idx_opt.and_then(resolve_idx);
                let right_info = right_idx_opt.and_then(resolve_idx);
                let mut dual_demand = Vec::new();
                if let Some(li) = &left_info {
                    dual_demand.push(li.item_id);
                }
                if let Some(ri) = &right_info {
                    dual_demand.push(ri.item_id);
                }
                reader_hub.set_demanded_items(state.collection_epoch, &dual_demand);

                if let Some(li) = left_info {
                    let lid = li.item_id;
                    let l_path = li.path;
                    let l_hub = li.hub_frame;
                    let l_raw_px = li.raw_px;
                    let rot_q = rotation_deg_to_quarters(state.rotation_deg);
                    let l_vis_px = rotated_visual_size(l_raw_px, rot_q);
                    let r_vis_px = right_info
                        .as_ref()
                        .map(|ri| rotated_visual_size(ri.raw_px, rot_q));

                    let layout = compute_dual_page_rects(
                        fit_rect,
                        l_vis_px,
                        r_vis_px,
                        f32::from(state.manga_page_gap_pt),
                        state.zoom,
                        [state.pan_x, state.pan_y],
                        state.fit_to_window,
                        ctx.pixels_per_point(),
                    );
                    active_image_rect = Some(layout.bounds_rect);
                    effective_pixel_scale_out = layout.effective_pixel_scale;

                    let l_frame_ref: Option<&ActiveDecodedFrame> = if l_hub.is_some() {
                        l_hub.as_deref()
                    } else if let Some(af) = active_frame
                        && af.item_id == Some(lid)
                    {
                        Some(af)
                    } else {
                        None
                    };

                    let painter = ui.painter();
                    if viewport_checkerboard {
                        paint_alpha_checkerboard(painter, canvas_rect, 12.0);
                    } else {
                        painter.rect_filled(canvas_rect, 0.0, viewport_bg);
                    }
                    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

                    if let Some(lf) = l_frame_ref {
                        let tex = reader_tex_cache.get_or_upload_frame(
                            &ctx,
                            lid,
                            lf,
                            color_lut,
                            color_revision,
                            aa_filter,
                            "dual-page",
                        );
                        paint_transformed_texture_rect(
                            painter,
                            canvas_rect,
                            tex.id(),
                            layout.left_rect,
                            uv,
                            state.flip_h,
                            state.flip_v,
                            rot_q,
                        );
                        diagnostics.image_width = lf.image.width;
                        diagnostics.image_height = lf.image.height;
                        diagnostics.last_decode_ms = lf.decode_ms;
                    } else {
                        painter.rect_filled(
                            layout.left_rect,
                            CornerRadius::same(4),
                            pal.bg_elevated,
                        );
                        painter.text(
                            layout.left_rect.center(),
                            Align2::CENTER_CENTER,
                            "Decoding...",
                            FontId::proportional(12.0),
                            pal.text_secondary,
                        );
                    }

                    if let (Some(ri), Some(r_rect)) = (&right_info, layout.right_rect) {
                        let rid = ri.item_id;
                        let r_path = &ri.path;
                        let r_frame_ref: Option<&ActiveDecodedFrame> = if ri.hub_frame.is_some() {
                            ri.hub_frame.as_deref()
                        } else if let Some(af) = active_frame
                            && af.item_id == Some(rid)
                        {
                            Some(af)
                        } else {
                            None
                        };
                        if let Some(rf) = r_frame_ref {
                            let tex = reader_tex_cache.get_or_upload_frame(
                                &ctx,
                                rid,
                                rf,
                                color_lut,
                                color_revision,
                                aa_filter,
                                "dual-page",
                            );
                            paint_transformed_texture_rect(
                                painter,
                                canvas_rect,
                                tex.id(),
                                r_rect,
                                uv,
                                state.flip_h,
                                state.flip_v,
                                rot_q,
                            );
                        } else {
                            painter.rect_filled(r_rect, CornerRadius::same(4), pal.bg_elevated);
                            painter.text(
                                r_rect.center(),
                                Align2::CENTER_CENTER,
                                "Decoding partner...",
                                FontId::proportional(12.0),
                                pal.text_secondary,
                            );
                        }

                        if !block_canvas_pointer
                            && resp.secondary_clicked()
                            && let Some(pos) = resp
                                .interact_pointer_pos()
                                .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
                        {
                            if r_rect.contains(pos) {
                                intents.push(ViewerUiIntent::ContextMenuRequested {
                                    pos,
                                    target_path: Some(r_path.clone()),
                                    target_item_id: Some(rid),
                                });
                            } else {
                                intents.push(ViewerUiIntent::ContextMenuRequested {
                                    pos,
                                    target_path: Some(l_path),
                                    target_item_id: Some(lid),
                                });
                            }
                        }
                    } else if !block_canvas_pointer
                        && resp.secondary_clicked()
                        && let Some(pos) = resp
                            .interact_pointer_pos()
                            .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
                    {
                        intents.push(ViewerUiIntent::ContextMenuRequested {
                            pos,
                            target_path: Some(l_path),
                            target_item_id: Some(lid),
                        });
                    }

                    diagnostics.single_tex_uploads =
                        tex_cache.upload_count() + reader_tex_cache.upload_count;
                    painted_generation = state.content_generation;
                } else {
                    status_banner(
                        ui,
                        canvas_rect,
                        "Decoding spread...",
                        state.current_path.as_deref(),
                        BannerKind::Loading,
                    );
                }
            } else {
                // Single Image Mode (high-performance Glow single texture / Overview / Tiled LOD)
                if !block_canvas_pointer
                    && resp.secondary_clicked()
                    && let Some(pos) = resp.interact_pointer_pos().or_else(|| {
                        ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))
                    })
                {
                    intents.push(ViewerUiIntent::ContextMenuRequested {
                        pos,
                        target_path: state.current_path.clone(),
                        target_item_id: state.active_item_id,
                    });
                }

                match state.load_status {
                    LoadStatus::Ready => {
                        if let Some(frame_data) = active_frame
                            && frame_data.content_generation == state.content_generation
                        {
                            let full_size = [frame_data.image.width, frame_data.image.height];
                            diagnostics.image_width = frame_data.image.width;
                            diagnostics.image_height = frame_data.image.height;
                            diagnostics.overview_width = frame_data.image.overview_width;
                            diagnostics.overview_height = frame_data.image.overview_height;
                            diagnostics.last_decode_ms = frame_data.decode_ms;

                            let rot_q = rotation_deg_to_quarters(state.rotation_deg);
                            let vis_size = rotated_visual_size(full_size, rot_q);
                            let ppp = ctx.pixels_per_point();
                            let paint_gen = if color_lut.is_some() {
                                frame_data.content_generation
                                    ^ color_revision.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                            } else {
                                frame_data.content_generation
                            };

                            // Committed Quick Edit stack: paint the edited preview instead of the
                            // decoded frame. `revision == 0` falls through to the untouched tiers.
                            let editable_pixels: Option<&[u8]> =
                                if let Some(pyramid) = &frame_data.image.pyramid {
                                    pyramid.first().map(|m| m.rgba8.as_slice())
                                } else {
                                    Some(frame_data.image.rgba8.as_slice())
                                };
                            let editable_size = frame_data
                                .image
                                .pyramid
                                .as_deref()
                                .and_then(|levels| levels.first())
                                .map(|m| [m.width.max(1), m.height.max(1)])
                                .unwrap_or([
                                    frame_data.image.overview_width.max(1),
                                    frame_data.image.overview_height.max(1),
                                ]);
                            let edited_tex = quick_edit_preview.texture_for(
                                &ctx,
                                QuickEditPreviewCtx {
                                    revision: state.edit.revision,
                                    content_generation: state.content_generation,
                                    source_size: Some(editable_size),
                                    source: editable_pixels,
                                    ops: &state.edit.stack,
                                    rotation_deg: state.rotation_deg,
                                    flip_h: state.flip_h,
                                    flip_v: state.flip_v,
                                    color_lut,
                                },
                            );

                            if let Some((edited, [ew, eh])) = edited_tex {
                                tiled_pool.clear();
                                tex_cache.clear();
                                if viewport_checkerboard {
                                    paint_alpha_checkerboard(ui.painter(), canvas_rect, 12.0);
                                }
                                // The preview is already rotated / flipped / cropped, so the paint
                                // call must not re-apply the display transform.
                                let tf = paint_image_in_canvas_with_bg_fit_rect(
                                    ui.painter(),
                                    canvas_rect,
                                    fit_rect,
                                    edited,
                                    [ew, eh],
                                    state.zoom,
                                    [state.pan_x, state.pan_y],
                                    state.fit_to_window,
                                    ppp,
                                    false,
                                    false,
                                    0,
                                    if viewport_checkerboard {
                                        egui::Color32::TRANSPARENT
                                    } else {
                                        viewport_bg
                                    },
                                );
                                active_image_rect = Some(tf.image_rect);
                                effective_pixel_scale_out = tf.effective_scale * ppp;
                                diagnostics.image_width = ew;
                                diagnostics.image_height = eh;
                                diagnostics.render_tier = "quick_edit_preview".to_owned();
                                diagnostics.single_tex_uploads = 0;
                                diagnostics.tiles_cached_gpu = 0;
                                diagnostics.tiles_gpu_bytes = 0;
                                if let Some(rect) = active_image_rect {
                                    page_transform = Some(RegionMapper::new(rect, false, false, 0));
                                }
                            } else if let Some(pyramid) = &frame_data.image.pyramid {
                                tex_cache.clear();
                                let tf = compute_viewport_transform_dpi(
                                    fit_rect,
                                    vis_size,
                                    state.zoom,
                                    [state.pan_x, state.pan_y],
                                    state.fit_to_window,
                                    ppp,
                                );
                                active_image_rect = Some(tf.image_rect);
                                let effective_pixel_scale =
                                    tf.effective_scale * ctx.pixels_per_point();
                                effective_pixel_scale_out = effective_pixel_scale;
                                let level_dims: Vec<[u32; 2]> =
                                    pyramid.iter().map(|m| [m.width, m.height]).collect();
                                let overview_buf: Cow<'_, [u8]> = if let Some(lut) = color_lut
                                    && !tiled_pool.has_overview_generation(paint_gen)
                                {
                                    Cow::Owned(lut.apply_rgba8_to_vec(&frame_data.image.rgba8))
                                } else {
                                    Cow::Borrowed(frame_data.image.rgba8.as_slice())
                                };
                                if viewport_checkerboard {
                                    paint_alpha_checkerboard(ui.painter(), canvas_rect, 12.0);
                                }
                                let report = tiled_pool.paint_tiled_image(
                                    TiledPaintCtx {
                                        ctx: &ctx,
                                        painter: ui.painter(),
                                        canvas_rect,
                                        image_rect: tf.image_rect,
                                        backdrop: if viewport_checkerboard {
                                            egui::Color32::TRANSPARENT
                                        } else {
                                            viewport_bg
                                        },
                                        generation: paint_gen,
                                        full_size,
                                        overview_size: [
                                            frame_data.image.overview_width,
                                            frame_data.image.overview_height,
                                        ],
                                        overview_rgba8: &overview_buf,
                                        level_dims: &level_dims,
                                        effective_pixel_scale,
                                        flip_h: state.flip_h,
                                        flip_v: state.flip_v,
                                        rotation_quarters: rot_q,
                                        defer_tile_uploads,
                                    },
                                    |level, tile_x, tile_y| {
                                        let mip = pyramid.get(usize::from(level))?;
                                        let mut padded =
                                            extract_padded_tile_rgba8(mip, tile_x, tile_y)?;
                                        if let Some(lut) = color_lut {
                                            lut.apply_rgba8_in_place(&mut padded.rgba8_512);
                                        }
                                        let image = ColorImage::from_rgba_unmultiplied(
                                            [
                                                VIEWPORT_TILE_SIZE_PX as usize,
                                                VIEWPORT_TILE_SIZE_PX as usize,
                                            ],
                                            &padded.rgba8_512,
                                        );
                                        Some(PaddedTileUpload {
                                            content_width: padded.content_width,
                                            content_height: padded.content_height,
                                            image,
                                        })
                                    },
                                );
                                pending_more_tiles = report.pending_more_tiles;
                                diagnostics.render_tier = "tiled_lod".to_owned();
                                diagnostics.active_lod = report.active_lod;
                                diagnostics.pyramid_levels = pyramid.len();
                                diagnostics.tiles_cached_gpu = report.tiles_cached_gpu;
                                diagnostics.tiles_gpu_bytes = report.tiles_cached_gpu * tile_bytes;
                                diagnostics.tiles_gpu_budget_bytes = report.tiles_gpu_budget_bytes;
                                diagnostics.tiles_uploaded_total = report.tiles_uploaded_total;
                                diagnostics.tiles_evicted_total = report.tiles_evicted_total;
                                diagnostics.gl_sub_image_reuses = report.gl_sub_image_reuses;
                                diagnostics.single_tex_uploads = tex_cache.upload_count();
                            } else if frame_data.image.is_streamed_overview {
                                tiled_pool.clear();
                                let tf = compute_viewport_transform_dpi(
                                    fit_rect,
                                    vis_size,
                                    state.zoom,
                                    [state.pan_x, state.pan_y],
                                    state.fit_to_window,
                                    ppp,
                                );
                                active_image_rect = Some(tf.image_rect);
                                effective_pixel_scale_out = tf.effective_scale * ppp;
                                let upload_buf: Cow<'_, [u8]> = if let Some(lut) = color_lut
                                    && tex_cache.current_generation() != Some(paint_gen)
                                {
                                    Cow::Owned(lut.apply_rgba8_to_vec(&frame_data.image.rgba8))
                                } else {
                                    Cow::Borrowed(frame_data.image.rgba8.as_slice())
                                };
                                let tex = tex_cache.get_or_upload_with_filter(
                                    &ctx,
                                    "active-viewer-overview",
                                    paint_gen,
                                    [
                                        frame_data.image.overview_width,
                                        frame_data.image.overview_height,
                                    ],
                                    &upload_buf,
                                    aa_filter,
                                );
                                let painter = ui.painter();
                                if viewport_checkerboard {
                                    paint_alpha_checkerboard(painter, canvas_rect, 12.0);
                                } else {
                                    painter.rect_filled(canvas_rect, 0.0, viewport_bg);
                                }
                                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                                paint_transformed_texture_rect(
                                    painter,
                                    canvas_rect,
                                    tex.id(),
                                    tf.image_rect,
                                    uv,
                                    state.flip_h,
                                    state.flip_v,
                                    rot_q,
                                );
                                diagnostics.render_tier = "streamed_overview".to_owned();
                                diagnostics.single_tex_uploads = tex_cache.upload_count();
                                diagnostics.tiles_cached_gpu = tiled_pool.cached_count();
                                diagnostics.tiles_gpu_bytes = 0;
                            } else {
                                tiled_pool.clear();
                                let upload_buf: Cow<'_, [u8]> = if let Some(lut) = color_lut
                                    && tex_cache.current_generation() != Some(paint_gen)
                                {
                                    Cow::Owned(lut.apply_rgba8_to_vec(&frame_data.image.rgba8))
                                } else {
                                    Cow::Borrowed(frame_data.image.rgba8.as_slice())
                                };
                                let tex = tex_cache.get_or_upload_with_filter(
                                    &ctx,
                                    "active-viewer-image",
                                    paint_gen,
                                    full_size,
                                    &upload_buf,
                                    aa_filter,
                                );
                                if viewport_checkerboard {
                                    paint_alpha_checkerboard(ui.painter(), canvas_rect, 12.0);
                                }
                                let tf = paint_image_in_canvas_with_bg_fit_rect(
                                    ui.painter(),
                                    canvas_rect,
                                    fit_rect,
                                    tex,
                                    full_size,
                                    state.zoom,
                                    [state.pan_x, state.pan_y],
                                    state.fit_to_window,
                                    ppp,
                                    state.flip_h,
                                    state.flip_v,
                                    rot_q,
                                    if viewport_checkerboard {
                                        egui::Color32::TRANSPARENT
                                    } else {
                                        viewport_bg
                                    },
                                );
                                active_image_rect = Some(tf.image_rect);
                                effective_pixel_scale_out = tf.effective_scale * ppp;
                                diagnostics.render_tier = "single_texture".to_owned();
                                diagnostics.single_tex_uploads = tex_cache.upload_count();
                                diagnostics.tiles_cached_gpu = tiled_pool.cached_count();
                                diagnostics.tiles_gpu_bytes = 0;
                            }
                            if let Some(rect) = active_image_rect {
                                page_transform = Some(RegionMapper::new(
                                    rect,
                                    state.flip_h,
                                    state.flip_v,
                                    i32::from(state.rotation_deg),
                                ));
                            }
                            painted_generation = frame_data.content_generation;
                        }
                    }
                    LoadStatus::Error => {
                        tex_cache.clear();
                        tiled_pool.clear();
                        painted_generation = state.content_generation;
                        let detail = state.last_error.as_ref().map(|e| e.message.as_str());
                        let title = state
                            .last_error
                            .as_ref()
                            .map(|e| format!("Cannot display image ({})", e.code))
                            .unwrap_or_else(|| "Cannot display image".to_owned());
                        status_banner(ui, canvas_rect, &title, detail, BannerKind::Error);
                    }
                    LoadStatus::Idle => {
                        tex_cache.clear();
                        tiled_pool.clear();
                        painted_generation = state.content_generation;
                        let empty_out = empty_state(
                            ui,
                            canvas_rect,
                            &EmptyStateSpec::new(Icon::Viewer, "No image open")
                                .subtitle("Open an image, archive, or folder, or drop files here")
                                .action("Open Image…", Some(Icon::OpenFile))
                                .shortcut("Ctrl+O")
                                .hint("Supports HEIC / WebP / PNG / JPEG / RAW / CBZ / PDF"),
                        );
                        if empty_out.action_rect != Rect::NOTHING {
                            semantics.push(ViewportSemanticNode {
                                id: "btn-empty-open-image".to_owned(),
                                role: "button".to_owned(),
                                label: "Open Image".to_owned(),
                                rect: Some(empty_out.action_rect),
                                enabled: ui.is_enabled(),
                                selected: false,
                                visible: true,
                                value: None,
                            });
                        }
                        if empty_out.action_clicked {
                            intents.push(ViewerUiIntent::OpenDialogRequested);
                        }
                    }
                    LoadStatus::Loading => {
                        status_banner(
                            ui,
                            canvas_rect,
                            "Decoding image...",
                            state.current_path.as_deref(),
                            BannerKind::Loading,
                        );
                    }
                }

                if let Some((origin, current)) = finished_ocr_drag {
                    let effective_kind = match state.region_tool {
                        viewer_protocol::RegionToolState::Armed { tool }
                        | viewer_protocol::RegionToolState::Dragging { tool, .. }
                            if tool == viewer_protocol::RegionToolKind::Translate =>
                        {
                            tool
                        }
                        _ if ocr_config.translate_enabled => viewer_protocol::RegionToolKind::Both,
                        _ => viewer_protocol::RegionToolKind::Ocr,
                    };
                    let drag = super::region_tool::drag_rect(origin, current);
                    if let Some(mapper) = page_transform {
                        if let Some(cmd) = super::region_tool::commit_command_with_config(
                            effective_kind,
                            &mapper,
                            drag,
                            MIN_REGION_EDGE_PT,
                            ocr_config,
                            ocr_params,
                        ) {
                            intents.push(ViewerUiIntent::Domain(cmd));
                        } else {
                            intents.push(ViewerUiIntent::RegionSelectionTooSmall);
                        }
                    } else {
                        intents.push(ViewerUiIntent::RegionSelectionUnsupported);
                    }
                }
            }

            if state.playlist.len() > 1 && canvas_rect.width() >= EDGE_NAV_ZONE_WIDTH * 2.5 {
                let (left_overlaps, right_overlaps) = active_image_rect
                    .map_or((false, false), |img_r| {
                        compute_edge_nav_overlap(canvas_rect, img_r, EDGE_NAV_ZONE_WIDTH)
                    });
                let (left_zone, right_zone) = compute_edge_nav_zones(
                    canvas_rect,
                    fit_top_inset_pt,
                    fit_bottom_inset_pt,
                    edge_nav_max_bottom_y,
                );
                let (left_resp, left_vis) = edge_nav_button(
                    ui,
                    "canvas-prev",
                    left_zone,
                    false,
                    left_overlaps,
                    true,
                    "Previous Page / Spread (Left)",
                );
                semantics.push(ViewportSemanticNode {
                    id: "btn-canvas-prev".to_owned(),
                    role: "button".to_owned(),
                    label: "Previous Image (Edge)".to_owned(),
                    rect: Some(left_zone),
                    enabled: ui.is_enabled(),
                    selected: false,
                    visible: left_vis,
                    value: None,
                });
                if left_resp.clicked() {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::Previous));
                }

                let (right_resp, right_vis) = edge_nav_button(
                    ui,
                    "canvas-next",
                    right_zone,
                    true,
                    right_overlaps,
                    true,
                    "Next Page / Spread (Right)",
                );
                semantics.push(ViewportSemanticNode {
                    id: "btn-canvas-next".to_owned(),
                    role: "button".to_owned(),
                    label: "Next Image (Edge)".to_owned(),
                    rect: Some(right_zone),
                    enabled: ui.is_enabled(),
                    selected: false,
                    visible: right_vis,
                    value: None,
                });
                if right_resp.clicked() {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::Next));
                }
            }

            if hovering_drop_files > 0 {
                paint_drop_overlay(ui, canvas_rect, "Drop image or folder to open");
            }

            semantics.push(ViewportSemanticNode {
                id: "image-viewport".to_owned(),
                role: "canvas".to_owned(),
                label: "Image Viewport".to_owned(),
                rect: Some(canvas_rect),
                enabled: true,
                selected: false,
                visible: true,
                value: state
                    .image_info
                    .as_ref()
                    .map(|i| format!("{}x{} zoom={:.2}", i.width, i.height, state.zoom)),
            });
        });

    CanvasStageOutcome {
        painted_generation,
        pending_more_tiles,
        active_image_rect,
        effective_pixel_scale: effective_pixel_scale_out,
        diagnostics,
        page_transform,
        region_drag,
        crop_drag,
        crop_hover_pos,
        manhwa_scroll,
    }
}

/// Computes the `(left_zone, right_zone)` rectangles for the large Back/Next edge navigation
/// buttons, clamping their bottom edge so they never intrude into an overlay or docked Filmstrip.
pub fn compute_edge_nav_zones(
    canvas_rect: Rect,
    fit_top_inset_pt: f32,
    fit_bottom_inset_pt: f32,
    edge_nav_max_bottom_y: Option<f32>,
) -> (Rect, Rect) {
    let edge_top =
        (canvas_rect.top() + (fit_top_inset_pt - 2.0).max(0.0)).min(canvas_rect.bottom());
    let mut edge_bot = (canvas_rect.bottom() - (fit_bottom_inset_pt - 2.0).max(0.0)).max(edge_top);
    if let Some(limit_y) = edge_nav_max_bottom_y {
        edge_bot = edge_bot.min(limit_y).max(edge_top);
    }
    let left_zone = Rect::from_min_max(
        Pos2::new(canvas_rect.left(), edge_top),
        Pos2::new(
            (canvas_rect.left() + EDGE_NAV_ZONE_WIDTH).min(canvas_rect.right()),
            edge_bot,
        ),
    );
    let right_zone = Rect::from_min_max(
        Pos2::new(
            (canvas_rect.right() - EDGE_NAV_ZONE_WIDTH).max(canvas_rect.left()),
            edge_top,
        ),
        Pos2::new(canvas_rect.right(), edge_bot),
    );
    (left_zone, right_zone)
}

#[derive(Clone, Copy, Debug)]
struct ManhwaZoomState {
    last_zoom: f32,
    last_total_h: f32,
    last_viewport_min_y: f32,
}

fn compute_manhwa_zoom_scroll_y(
    prev_viewport_min_y: f32,
    top_pad: f32,
    prev_total_h: f32,
    new_total_h: f32,
    anchor_y_in_canvas: f32,
) -> f32 {
    if prev_total_h <= 1.0 || new_total_h <= 1.0 {
        return prev_viewport_min_y.max(0.0);
    }
    let strip_anchor = (prev_viewport_min_y - top_pad + anchor_y_in_canvas).max(0.0);
    let ratio = strip_anchor / prev_total_h;
    (ratio * new_total_h - anchor_y_in_canvas + top_pad).max(0.0)
}

/// Normalize discrete mouse-wheel scroll speed for tall Manhwa strips while keeping
/// trackpad 1:1 natural pixel scrolling untouched.
fn compute_manhwa_wheel_scroll_multiplier(
    viewport_h: f32,
    line_scroll_speed: f32,
    is_trackpad: bool,
) -> f32 {
    if is_trackpad {
        return 1.0;
    }
    let base_step = line_scroll_speed.max(1.0);
    let target_step = (viewport_h * 0.18).clamp(110.0, 220.0);
    (target_step / base_step).clamp(1.5, 6.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manhwa_zoom_scroll_preserves_anchor_point() {
        // Total height doubles (zoom 1.0 -> 2.0), viewport was at 500pt with anchor 300pt down
        // inside canvas (top_pad=40): strip_anchor = 500 - 40 + 300 = 760 -> 760/2000 = 0.38.
        // At total_h = 4000, new strip_anchor = 1520, new scroll_y = 1520 - 300 + 40 = 1260.
        let target = compute_manhwa_zoom_scroll_y(500.0, 40.0, 2000.0, 4000.0, 300.0);
        assert!((target - 1260.0).abs() < 1e-3, "target={target}");
    }

    #[test]
    fn edge_nav_zones_never_overlap_overlay_or_docked_filmstrip() {
        // Overlay mode: canvas spans full screen height, overlay filmstrip sits above status bar
        let full_canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let overlay_filmstrip = Rect::from_min_max(Pos2::new(0.0, 680.0), Pos2::new(1280.0, 774.0));
        let (left_ov, right_ov) =
            compute_edge_nav_zones(full_canvas, 38.0, 26.0, Some(overlay_filmstrip.top()));
        assert!(left_ov.bottom() <= overlay_filmstrip.top());
        assert!(right_ov.bottom() <= overlay_filmstrip.top());
        assert!((left_ov.bottom() - 680.0).abs() < 1e-3);

        // Docked mode: CentralPanel's canvas_rect already ends at filmstrip top
        let docked_canvas = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 680.0));
        let (left_dk, right_dk) = compute_edge_nav_zones(docked_canvas, 38.0, 2.0, None);
        assert!(left_dk.bottom() <= overlay_filmstrip.top());
        assert!(right_dk.bottom() <= overlay_filmstrip.top());
    }

    #[test]
    fn manhwa_wheel_scroll_multiplier_normalizes_mouse_and_preserves_trackpad() {
        // Trackpad stays 1:1 regardless of viewport height.
        assert_eq!(
            compute_manhwa_wheel_scroll_multiplier(900.0, 40.0, true),
            1.0
        );
        // Typical 900pt viewport with egui default 40pt/line -> 162pt/notch -> 4.05x.
        let m900 = compute_manhwa_wheel_scroll_multiplier(900.0, 40.0, false);
        assert!((m900 - 4.05).abs() < 1e-3, "m900={m900}");
        // Clamped on very small and very tall viewports.
        assert_eq!(
            compute_manhwa_wheel_scroll_multiplier(300.0, 40.0, false),
            2.75
        );
        assert_eq!(
            compute_manhwa_wheel_scroll_multiplier(2000.0, 40.0, false),
            5.5
        );
    }
}
