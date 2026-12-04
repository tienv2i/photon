//! Adjustment & Filter modals for Photon Editor, strictly complying with UI Rules #15–#16:
//! - `transparent_backdrop: true` (canvas keeps true brightness/colors)
//! - `auto_fit_height: true` (`fixed_height: None`, no scrollbars when viewport fits)
//! - Footer: `Live Preview` toggle on the left, `Apply | Cancel` on the right
//! - Interactive `Curves` graph (with background histogram + Fritsch-Carlson monotonic spline)
//!   and `Levels` histogram preview
//! - Cached viewport Live Preview texture (`0` idle GPU uploads, respects Selection & Layer Mask)

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use comp_egui_kit::{
    ButtonVariant, DesignTokens, DialogAction, DialogFooterButton, DialogFooterSpec, Icon,
    ModalDialogOptions, ScrubberSpec, SegmentOption, active_palette, labeled_scrubber,
    modal_dialog_with_footer_opts, segmented_control_sized, setting_row, setting_toggle_row,
};
use editor_core::SharedDocumentStore;
use editor_core::filters::{
    ImageHistogram, apply_adjustment_to_mask, apply_adjustment_to_surface, apply_filter_to_mask,
    apply_filter_to_surface, build_curve_lut, compute_surface_histogram,
};
use editor_core::{LayerContent, composite_rect_layers};
use editor_protocol::{
    AdjustmentSpec, CurvePoint, DocumentId, DocumentSummary, FilterSpec, LayerEditTarget, LayerId,
    LayerKind, LevelsChannelSpec,
};
use egui::{Color32, ColorImage, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};

use super::EditorUiIntent;

/// Single source of truth for EVERY Adjustment and Spatial Filter in Photon Editor.
/// Permanent rule (`crates/apps/image-editor/AGENTS.md`): every item in the `Filter` menu
/// MUST be registered here so `All Filters…`, the `Filter` menu, and `Adjustment Layer`
/// dialogs stay 100% synchronized.
#[derive(Debug, Clone)]
pub enum CatalogFilterKind {
    Adjustment(AdjustmentSpec),
    Filter(FilterSpec),
}

pub struct FilterCatalogEntry {
    #[allow(dead_code)]
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub is_adjustment: bool,
    pub default_kind: fn() -> CatalogFilterKind,
}

pub const ALL_FILTER_CATALOG: &[FilterCatalogEntry] = &[
    // ── 12 Adjustments (available in Filter > Adjustments, All Filters…, and Adjustment Layers) ──
    FilterCatalogEntry {
        id: "adj-brightness",
        label: "Brightness / Contrast",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || {
            CatalogFilterKind::Adjustment(AdjustmentSpec::default_brightness_contrast())
        },
    },
    FilterCatalogEntry {
        id: "adj-levels",
        label: "Levels",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_levels()),
    },
    FilterCatalogEntry {
        id: "adj-curves",
        label: "Curves",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_curves()),
    },
    FilterCatalogEntry {
        id: "adj-exposure",
        label: "Exposure",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_exposure()),
    },
    FilterCatalogEntry {
        id: "adj-hue-sat",
        label: "Hue / Saturation",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_hue_saturation()),
    },
    FilterCatalogEntry {
        id: "adj-color-balance",
        label: "Color Balance",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_color_balance()),
    },
    FilterCatalogEntry {
        id: "adj-vibrance",
        label: "Vibrance",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_vibrance()),
    },
    FilterCatalogEntry {
        id: "adj-bw",
        label: "Black & White",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::default_black_and_white()),
    },
    FilterCatalogEntry {
        id: "adj-invert",
        label: "Invert",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::Invert),
    },
    FilterCatalogEntry {
        id: "adj-desaturate",
        label: "Desaturate",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::Desaturate),
    },
    FilterCatalogEntry {
        id: "adj-posterize",
        label: "Posterize",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::Posterize { levels: 4 }),
    },
    FilterCatalogEntry {
        id: "adj-threshold",
        label: "Threshold",
        group: "Adjustments",
        is_adjustment: true,
        default_kind: || CatalogFilterKind::Adjustment(AdjustmentSpec::Threshold { level: 128 }),
    },
    // ── 10 Spatial Filters (available in Filter > Blur/Sharpen/Noise/Stylize and All Filters…) ──
    FilterCatalogEntry {
        id: "flt-gaussian",
        label: "Gaussian Blur",
        group: "Blur",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::GaussianBlur { radius: 4.0 }),
    },
    FilterCatalogEntry {
        id: "flt-box-blur",
        label: "Box Blur",
        group: "Blur",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::BoxBlur { radius: 4 }),
    },
    FilterCatalogEntry {
        id: "flt-motion-blur",
        label: "Motion Blur",
        group: "Blur",
        is_adjustment: false,
        default_kind: || {
            CatalogFilterKind::Filter(FilterSpec::MotionBlur {
                angle_deg: 0.0,
                distance: 16.0,
            })
        },
    },
    FilterCatalogEntry {
        id: "flt-unsharp",
        label: "Unsharp Mask",
        group: "Sharpen",
        is_adjustment: false,
        default_kind: || {
            CatalogFilterKind::Filter(FilterSpec::UnsharpMask {
                amount: 100.0,
                radius: 2.0,
                threshold: 0,
            })
        },
    },
    FilterCatalogEntry {
        id: "flt-sharpen",
        label: "Sharpen",
        group: "Sharpen",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::Sharpen { strength: 1.0 }),
    },
    FilterCatalogEntry {
        id: "flt-high-pass",
        label: "High Pass",
        group: "Sharpen",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::HighPass { radius: 3.0 }),
    },
    FilterCatalogEntry {
        id: "flt-noise",
        label: "Add Noise",
        group: "Noise",
        is_adjustment: false,
        default_kind: || {
            CatalogFilterKind::Filter(FilterSpec::AddNoise {
                amount: 15.0,
                gaussian: true,
                monochromatic: false,
                seed: 42,
            })
        },
    },
    FilterCatalogEntry {
        id: "flt-median",
        label: "Median",
        group: "Noise",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::Median { radius: 2 }),
    },
    FilterCatalogEntry {
        id: "flt-mosaic",
        label: "Mosaic",
        group: "Stylize",
        is_adjustment: false,
        default_kind: || CatalogFilterKind::Filter(FilterSpec::Mosaic { cell_size: 8 }),
    },
    FilterCatalogEntry {
        id: "flt-vignette",
        label: "Vignette",
        group: "Stylize",
        is_adjustment: false,
        default_kind: || {
            CatalogFilterKind::Filter(FilterSpec::Vignette {
                amount: -35.0,
                midpoint: 50.0,
                feather: 50.0,
            })
        },
    },
];

/// Tone calibration eyedropper mode shared by `Levels` and `Curves` dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneEyedropper {
    Black,
    Gray,
    White,
}

#[derive(Debug, Clone)]
pub struct AdjustmentModalState {
    pub spec: AdjustmentSpec,
    pub live_preview: bool,
    pub channel_idx: usize,
    pub balance_tone_idx: usize,
    pub as_adjustment_layer: bool,
    pub target_layer_id: Option<LayerId>,
    pub histogram: Option<ImageHistogram>,
    pub active_eyedropper: Option<ToneEyedropper>,
    pub last_dialog_rect: Option<Rect>,
}

impl AdjustmentModalState {
    pub fn new_destructive(spec: AdjustmentSpec, histogram: Option<ImageHistogram>) -> Self {
        Self {
            spec,
            live_preview: true,
            channel_idx: 0,
            balance_tone_idx: 1, // Midtones
            as_adjustment_layer: false,
            target_layer_id: None,
            histogram,
            active_eyedropper: None,
            last_dialog_rect: None,
        }
    }

    pub fn new_layer(
        spec: AdjustmentSpec,
        target_layer_id: Option<LayerId>,
        histogram: Option<ImageHistogram>,
    ) -> Self {
        Self {
            spec,
            live_preview: true,
            channel_idx: 0,
            balance_tone_idx: 1,
            as_adjustment_layer: true,
            target_layer_id,
            histogram,
            active_eyedropper: None,
            last_dialog_rect: None,
        }
    }
}

/// Apply a sampled `[r, g, b]` canvas pixel from the Black / Gray / White eyedropper to `Levels` or `Curves`.
pub fn apply_tone_eyedropper(spec: &mut AdjustmentSpec, dropper: ToneEyedropper, rgb_px: [u8; 3]) {
    let [r, g, b] = rgb_px;
    match spec {
        AdjustmentSpec::Levels {
            red, green, blue, ..
        } => match dropper {
            ToneEyedropper::Black => {
                for (ch, v) in [(red, r), (green, g), (blue, b)] {
                    ch.input_black = v.min(ch.input_white.saturating_sub(2)).min(253);
                }
            }
            ToneEyedropper::White => {
                for (ch, v) in [(red, r), (green, g), (blue, b)] {
                    ch.input_white = v.max(ch.input_black.saturating_add(2)).max(2);
                }
            }
            ToneEyedropper::Gray => {
                // White-balance midtones: shift each channel's gamma so the sampled color
                // maps to neutral luminance `(0.299*R + 0.587*G + 0.114*B)`.
                let target =
                    (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
                let target = target.clamp(0.05, 0.95);
                for (ch, v) in [(red, r), (green, g), (blue, b)] {
                    let ib = f32::from(ch.input_black);
                    let iw = f32::from(ch.input_white).max(ib + 2.0);
                    let norm = ((f32::from(v) - ib) / (iw - ib)).clamp(0.02, 0.98);
                    // norm^(1/gamma) = target  =>  gamma = ln(norm) / ln(target)
                    ch.gamma = (norm.ln() / target.ln()).clamp(0.1, 9.99);
                }
            }
        },
        AdjustmentSpec::Curves {
            red, green, blue, ..
        } => match dropper {
            ToneEyedropper::Black => {
                for (pts, v) in [(red, r), (green, g), (blue, b)] {
                    let x = (f32::from(v) / 255.0).clamp(0.0, 0.92);
                    if let Some(first) = pts.first_mut() {
                        first.x = x;
                        first.y = 0.0;
                    }
                    pts.retain(|p| p.x >= x - 1e-4);
                }
            }
            ToneEyedropper::White => {
                for (pts, v) in [(red, r), (green, g), (blue, b)] {
                    let x = (f32::from(v) / 255.0).clamp(0.08, 1.0);
                    if let Some(last) = pts.last_mut() {
                        last.x = x;
                        last.y = 1.0;
                    }
                    pts.retain(|p| p.x <= x + 1e-4);
                }
            }
            ToneEyedropper::Gray => {
                let target =
                    (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
                let target = target.clamp(0.05, 0.95);
                for (pts, v) in [(red, r), (green, g), (blue, b)] {
                    let x = (f32::from(v) / 255.0).clamp(0.04, 0.96);
                    if let Some(existing) = pts.iter_mut().find(|p| (p.x - x).abs() < 0.05) {
                        existing.x = x;
                        existing.y = target;
                    } else {
                        pts.push(CurvePoint { x, y: target });
                        pts.sort_by(|a, b| a.x.total_cmp(&b.x));
                    }
                }
            }
        },
        _ => {}
    }
}

#[derive(Debug, Clone)]
pub struct FilterModalState {
    pub spec: FilterSpec,
    pub live_preview: bool,
}

impl FilterModalState {
    pub fn new(spec: FilterSpec) -> Self {
        Self {
            spec,
            live_preview: true,
        }
    }
}

/// Cached Live Preview texture for Adjustment/Filter modals (`0` idle GPU uploads).
#[derive(Default)]
pub struct FilterPreviewCache {
    key: Option<(DocumentId, u64, u64)>,
    texture: Option<TextureHandle>,
    canvas_dims: (u32, u32),
}

impl FilterPreviewCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.texture = None;
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    /// Recomputes the preview texture only when `(doc_id, doc_rev, spec_hash)` changes.
    pub fn ensure_preview(
        &mut self,
        ctx: &egui::Context,
        doc_store: &SharedDocumentStore,
        doc_id: DocumentId,
        doc_rev: u64,
        adj_modal: Option<&AdjustmentModalState>,
        filter_modal: Option<&FilterModalState>,
    ) {
        enum ActivePreview<'a> {
            Adj(&'a AdjustmentModalState),
            Filter(&'a FilterModalState),
        }
        let active = if let Some(a) = adj_modal.filter(|m| m.live_preview) {
            ActivePreview::Adj(a)
        } else if let Some(f) = filter_modal.filter(|m| m.live_preview) {
            ActivePreview::Filter(f)
        } else {
            self.clear();
            return;
        };

        let mut hasher = DefaultHasher::new();
        match active {
            ActivePreview::Adj(a) => {
                1u8.hash(&mut hasher);
                a.as_adjustment_layer.hash(&mut hasher);
                a.target_layer_id.map(|id| id.0).hash(&mut hasher);
                if let Ok(b) = serde_json::to_vec(&a.spec) {
                    b.hash(&mut hasher);
                }
            }
            ActivePreview::Filter(f) => {
                2u8.hash(&mut hasher);
                if let Ok(b) = serde_json::to_vec(&f.spec) {
                    b.hash(&mut hasher);
                }
            }
        }
        let spec_hash = hasher.finish();
        let next_key = (doc_id, doc_rev, spec_hash);
        if self.key == Some(next_key) && self.texture.is_some() {
            return;
        }

        let rendered = {
            let Ok(guard) = doc_store.read() else {
                return;
            };
            let Some(doc) = guard.get(doc_id) else {
                return;
            };
            let cw = doc.canvas_width;
            let ch = doc.canvas_height;
            if cw == 0 || ch == 0 {
                return;
            }
            // Clone layer stack cheaply (CoW tiles share Arc buffers, 0 pixel copy for untouched tiles).
            let mut layers = doc.layers.clone();
            let active_id = doc.active_layer_id;
            let edit_target = doc.active_edit_target;
            let selection = doc.selection().cloned();

            match active {
                ActivePreview::Adj(a) => {
                    if a.as_adjustment_layer {
                        if let Some(tid) = a.target_layer_id {
                            if let Some(layer) = layers.iter_mut().find(|l| l.meta.id == tid) {
                                layer.content = LayerContent::Adjustment(a.spec.clone());
                            }
                        } else {
                            let insert_idx = active_id
                                .and_then(|aid| layers.iter().position(|l| l.meta.id == aid))
                                .map(|p| p + 1)
                                .unwrap_or(layers.len());
                            let preview_layer = editor_core::Layer::new_adjustment(
                                LayerId(u64::MAX),
                                "Preview".to_owned(),
                                a.spec.clone(),
                            );
                            layers.insert(insert_idx, preview_layer);
                        }
                    } else if let Some(aid) = active_id
                        && let Some(layer) = layers.iter_mut().find(|l| l.meta.id == aid)
                        && !layer.meta.locked
                    {
                        if edit_target == LayerEditTarget::Mask && a.spec.supports_mask_target() {
                            if let Some(mask) = layer.mask.as_mut() {
                                let modified = apply_adjustment_to_mask(
                                    mask,
                                    layer.meta.mask_offset_x,
                                    layer.meta.mask_offset_y,
                                    cw,
                                    ch,
                                    selection.as_ref(),
                                    &a.spec,
                                );
                                for (coord, entry) in modified {
                                    mask.set_tile(coord, Some(entry));
                                }
                            }
                        } else {
                            let ox = layer.meta.offset_x;
                            let oy = layer.meta.offset_y;
                            if let Some(surf) = layer.raster_surface_mut() {
                                let modified = apply_adjustment_to_surface(
                                    surf,
                                    ox,
                                    oy,
                                    selection.as_ref(),
                                    &a.spec,
                                );
                                for (coord, entry) in modified {
                                    surf.set_tile(coord, Some(entry));
                                }
                            }
                        }
                    }
                }
                ActivePreview::Filter(f) => {
                    if let Some(aid) = active_id
                        && let Some(layer) = layers.iter_mut().find(|l| l.meta.id == aid)
                        && !layer.meta.locked
                    {
                        if edit_target == LayerEditTarget::Mask && f.spec.supports_mask_target() {
                            if let Some(mask) = layer.mask.as_mut() {
                                let modified = apply_filter_to_mask(
                                    mask,
                                    layer.meta.mask_offset_x,
                                    layer.meta.mask_offset_y,
                                    cw,
                                    ch,
                                    selection.as_ref(),
                                    &f.spec,
                                );
                                for (coord, entry) in modified {
                                    mask.set_tile(coord, Some(entry));
                                }
                            }
                        } else {
                            let ox = layer.meta.offset_x;
                            let oy = layer.meta.offset_y;
                            let alpha_lock = layer.meta.alpha_lock;
                            if let Some(surf) = layer.raster_surface_mut() {
                                let modified = apply_filter_to_surface(
                                    surf,
                                    ox,
                                    oy,
                                    cw,
                                    ch,
                                    selection.as_ref(),
                                    alpha_lock,
                                    &f.spec,
                                );
                                for (coord, entry) in modified {
                                    surf.set_tile(coord, Some(entry));
                                }
                            }
                        }
                    }
                }
            }

            // Composite preview image (cap max side to 1024px for responsive slider scrubbing).
            let bg = doc.effective_background();
            let max_side = cw.max(ch);
            let (pw, ph, rgba) = if max_side <= 1024 {
                let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
                composite_rect_layers(&layers, bg, 0, 0, cw, ch, &mut out);
                (cw, ch, out)
            } else {
                let scale = 1024.0 / max_side as f32;
                let pw = ((cw as f32 * scale).round() as u32).max(1);
                let ph = ((ch as f32 * scale).round() as u32).max(1);
                let mut full = vec![0u8; (cw as usize) * (ch as usize) * 4];
                composite_rect_layers(&layers, bg, 0, 0, cw, ch, &mut full);
                let mut small = vec![0u8; (pw as usize) * (ph as usize) * 4];
                for y in 0..ph {
                    let sy = ((y as u64 * ch as u64) / ph as u64).min(ch as u64 - 1) as usize;
                    for x in 0..pw {
                        let sx = ((x as u64 * cw as u64) / pw as u64).min(cw as u64 - 1) as usize;
                        let sidx = (sy * cw as usize + sx) * 4;
                        let didx = (y as usize * pw as usize + x as usize) * 4;
                        small[didx..didx + 4].copy_from_slice(&full[sidx..sidx + 4]);
                    }
                }
                (pw, ph, small)
            };
            (cw, ch, pw, ph, rgba)
        };

        let (cw, ch, pw, ph, rgba) = rendered;
        let img = ColorImage::from_rgba_unmultiplied([pw as usize, ph as usize], &rgba);
        let tex = ctx.load_texture("editor_filter_live_preview", img, TextureOptions::LINEAR);
        self.key = Some(next_key);
        self.texture = Some(tex);
        self.canvas_dims = (cw, ch);
    }
}

pub fn compute_active_layer_histogram(
    doc_store: &SharedDocumentStore,
    doc_id: DocumentId,
) -> Option<ImageHistogram> {
    let guard = doc_store.read().ok()?;
    let doc = guard.get(doc_id)?;
    let aid = doc.active_layer_id?;
    let layer = doc.layers.iter().find(|l| l.meta.id == aid)?;
    let surf = layer.render_surface()?;
    Some(compute_surface_histogram(
        surf,
        layer.meta.offset_x,
        layer.meta.offset_y,
        doc.selection(),
    ))
}

/// Renders the active Adjustment modal (Rules #15–#16). Returns `true` if modal should remain open.
pub fn render_adjustment_modal(
    ctx: &egui::Context,
    doc: &DocumentSummary,
    modal: &mut AdjustmentModalState,
    intents: &mut Vec<EditorUiIntent>,
) -> bool {
    let active_layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
    let can_confirm = if modal.as_adjustment_layer {
        true
    } else if let Some(layer) = active_layer {
        if layer.locked {
            false
        } else if doc.active_edit_target == LayerEditTarget::Mask {
            layer.has_mask && modal.spec.supports_mask_target()
        } else {
            layer.kind == LayerKind::Raster || layer.kind == LayerKind::Adjustment
        }
    } else {
        false
    };

    let live_preview = modal.live_preview;
    let live_preview_btn = DialogFooterButton::new(
        DialogAction::Extra(1),
        "Live Preview",
        ButtonVariant::Secondary,
    )
    .with_icon(Some(if live_preview {
        Icon::Eye
    } else {
        Icon::EyeOff
    }))
    .with_selected(live_preview);
    let apply_btn = DialogFooterButton::new(DialogAction::Ok, "Apply", ButtonVariant::Primary)
        .with_enabled(can_confirm);
    let cancel_btn =
        DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary);
    let footer = DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn]);

    let title = if modal.as_adjustment_layer {
        format!("Adjustment Layer — {}", modal.spec.label())
    } else {
        modal.spec.label().to_owned()
    };
    let width = match modal.spec {
        AdjustmentSpec::Curves { .. } | AdjustmentSpec::Levels { .. } => 380.0,
        _ => 360.0,
    };

    let mut open = true;
    let out = modal_dialog_with_footer_opts(
        ctx,
        &title,
        width,
        &mut open,
        &footer,
        ModalDialogOptions {
            id_salt: Some("editor_adjustment_modal"),
            fixed_height: None,
            auto_fit_height: true,
            transparent_backdrop: true,
        },
        |ui| {
            let cur_label = modal.spec.label();
            let mut switched_to_filter: Option<FilterSpec> = None;
            setting_row(ui, "Filter", |ui, w| {
                egui::ComboBox::from_id_salt("all_filters_adj_selector")
                    .width(w)
                    .selected_text(cur_label)
                    .show_ui(ui, |ui| {
                        for entry in ALL_FILTER_CATALOG {
                            if modal.as_adjustment_layer && !entry.is_adjustment {
                                continue;
                            }
                            let selected = entry.label == cur_label;
                            let display = if modal.as_adjustment_layer {
                                entry.label.to_owned()
                            } else {
                                format!("{} — {}", entry.group, entry.label)
                            };
                            if ui.selectable_label(selected, display).clicked() && !selected {
                                modal.active_eyedropper = None;
                                match (entry.default_kind)() {
                                    CatalogFilterKind::Adjustment(next_adj) => {
                                        modal.spec = next_adj;
                                        modal.channel_idx = 0;
                                    }
                                    CatalogFilterKind::Filter(next_flt) => {
                                        switched_to_filter = Some(next_flt);
                                    }
                                }
                            }
                        }
                    });
            });
            if modal.target_layer_id.is_none() {
                setting_row(ui, "Apply To", |ui, w| {
                    let opts = [
                        comp_egui_kit::SegmentOption {
                            id: "adj-scope-layer",
                            label: "Layer",
                            icon: None,
                            tooltip: "Apply to active layer",
                        },
                        comp_egui_kit::SegmentOption {
                            id: "adj-scope-adj-layer",
                            label: "Adj. Layer",
                            icon: None,
                            tooltip: "Create non-destructive Adjustment Layer",
                        },
                    ];
                    let out = comp_egui_kit::segmented_control_sized(
                        ui,
                        &opts,
                        usize::from(modal.as_adjustment_layer),
                        w,
                        comp_egui_kit::DesignTokens::CONTROL_HEIGHT,
                    );
                    if let Some(idx) = out.clicked_index {
                        modal.as_adjustment_layer = idx == 1;
                    }
                });
            }
            ui.separator();
            render_adjustment_body(ui, modal);
            if let Some(next_flt) = switched_to_filter {
                intents.push(EditorUiIntent::OpenFilterDialog(next_flt));
            }
        },
    );
    modal.last_dialog_rect = out.as_ref().and_then(|o| o.dialog_rect);

    match out.and_then(|o| o.action) {
        Some(DialogAction::Extra(1)) => {
            modal.live_preview = !modal.live_preview;
            true
        }
        Some(DialogAction::Ok) if can_confirm => {
            if modal.as_adjustment_layer {
                if let Some(tid) = modal.target_layer_id {
                    intents.push(EditorUiIntent::UpdateAdjustmentLayer {
                        layer_id: tid,
                        spec: modal.spec.clone(),
                        gesture_id: None,
                    });
                } else {
                    intents.push(EditorUiIntent::AddAdjustmentLayer {
                        name: None,
                        spec: modal.spec.clone(),
                    });
                }
            } else {
                intents.push(EditorUiIntent::ApplyColorAdjustment(modal.spec.clone()));
            }
            false
        }
        Some(DialogAction::Cancel) => false,
        _ => open,
    }
}

fn render_adjustment_body(ui: &mut egui::Ui, modal: &mut AdjustmentModalState) {
    let pal = active_palette(ui.ctx());
    let channel_idx = &mut modal.channel_idx;
    let balance_tone_idx = &mut modal.balance_tone_idx;
    let active_eyedropper = &mut modal.active_eyedropper;
    let hist = modal.histogram.as_ref();

    match &mut modal.spec {
        AdjustmentSpec::BrightnessContrast {
            brightness,
            contrast,
            use_legacy,
        } => {
            setting_row(ui, "Brightness", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    brightness,
                    &ScrubberSpec {
                        id_salt: "adj_bc_brightness",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Contrast", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    contrast,
                    &ScrubberSpec {
                        id_salt: "adj_bc_contrast",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_toggle_row(ui, "Use Legacy", use_legacy, "adj_bc_legacy");
        }
        AdjustmentSpec::Exposure {
            exposure,
            offset,
            gamma,
        } => {
            setting_row(ui, "Exposure", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    exposure,
                    &ScrubberSpec {
                        id_salt: "adj_exp_ev",
                        label: "",
                        min: -5.0,
                        max: 5.0,
                        default_value: 0.0,
                        step: 0.05,
                        decimals: 2,
                        suffix: " EV",
                    },
                );
            });
            setting_row(ui, "Offset", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    offset,
                    &ScrubberSpec {
                        id_salt: "adj_exp_off",
                        label: "",
                        min: -0.5,
                        max: 0.5,
                        default_value: 0.0,
                        step: 0.01,
                        decimals: 2,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Gamma", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    gamma,
                    &ScrubberSpec {
                        id_salt: "adj_exp_gamma",
                        label: "",
                        min: 0.1,
                        max: 9.99,
                        default_value: 1.0,
                        step: 0.05,
                        decimals: 2,
                        suffix: "",
                    },
                );
            });
        }
        AdjustmentSpec::HueSaturation {
            hue,
            saturation,
            lightness,
            colorize,
        } => {
            setting_row(ui, "Hue", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    hue,
                    &ScrubberSpec {
                        id_salt: "adj_hsl_hue",
                        label: "",
                        min: -180.0,
                        max: 180.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "°",
                    },
                );
            });
            setting_row(ui, "Saturation", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    saturation,
                    &ScrubberSpec {
                        id_salt: "adj_hsl_sat",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Lightness", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    lightness,
                    &ScrubberSpec {
                        id_salt: "adj_hsl_light",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_toggle_row(ui, "Colorize", colorize, "adj_hsl_colorize");
        }
        AdjustmentSpec::ColorBalance {
            shadows,
            midtones,
            highlights,
            preserve_luminosity,
        } => {
            setting_row(ui, "Tone", |ui, w| {
                let seg = segmented_control_sized(
                    ui,
                    &[
                        SegmentOption {
                            id: "cb-shadows",
                            label: "Shadows",
                            icon: None,
                            tooltip: "Shadows",
                        },
                        SegmentOption {
                            id: "cb-midtones",
                            label: "Midtones",
                            icon: None,
                            tooltip: "Midtones",
                        },
                        SegmentOption {
                            id: "cb-highlights",
                            label: "Highlights",
                            icon: None,
                            tooltip: "Highlights",
                        },
                    ],
                    *balance_tone_idx,
                    w,
                    DesignTokens::CONTROL_HEIGHT,
                );
                if let Some(new_idx) = seg.clicked_index {
                    *balance_tone_idx = new_idx;
                }
            });
            let active_arr = match *balance_tone_idx {
                0 => shadows,
                2 => highlights,
                _ => midtones,
            };
            setting_row(ui, "Cyan / Red", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut active_arr[0],
                    &ScrubberSpec {
                        id_salt: "adj_cb_cr",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Magenta / Green", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut active_arr[1],
                    &ScrubberSpec {
                        id_salt: "adj_cb_mg",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Yellow / Blue", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut active_arr[2],
                    &ScrubberSpec {
                        id_salt: "adj_cb_yb",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_toggle_row(ui, "Preserve Luma", preserve_luminosity, "adj_cb_luma");
        }
        AdjustmentSpec::Vibrance {
            vibrance,
            saturation,
        } => {
            setting_row(ui, "Vibrance", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    vibrance,
                    &ScrubberSpec {
                        id_salt: "adj_vib_v",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Saturation", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    saturation,
                    &ScrubberSpec {
                        id_salt: "adj_vib_s",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
        }
        AdjustmentSpec::Levels {
            rgb,
            red,
            green,
            blue,
        } => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                egui::ComboBox::from_id_salt("adj_levels_channel")
                    .width(74.0)
                    .selected_text(channel_name(*channel_idx))
                    .show_ui(ui, |ui| {
                        for (idx, name) in ["RGB", "Red", "Green", "Blue"].iter().enumerate() {
                            ui.selectable_value(channel_idx, idx, *name);
                        }
                    });
                render_tone_eyedropper_strip(ui, active_eyedropper);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let ch_target: &mut LevelsChannelSpec = match *channel_idx {
                        1 => red,
                        2 => green,
                        3 => blue,
                        _ => rgb,
                    };
                    if ui
                        .add(egui::Button::new("Reset").min_size(Vec2::new(46.0, 24.0)))
                        .clicked()
                    {
                        *ch_target = LevelsChannelSpec::default();
                    }
                    if ui
                        .add_enabled(
                            hist.is_some_and(|h| h.total_pixels > 0),
                            egui::Button::new("Auto").min_size(Vec2::new(42.0, 24.0)),
                        )
                        .clicked()
                        && let Some(h) = hist
                    {
                        apply_auto_levels_channel(h, *channel_idx, ch_target);
                    }
                });
            });
            ui.add_space(4.0);
            let ch: &mut LevelsChannelSpec = match *channel_idx {
                1 => red,
                2 => green,
                3 => blue,
                _ => rgb,
            };
            draw_interactive_levels_histogram(ui, hist, *channel_idx, ch, 90.0);
            let mut in_black = ch.input_black as f32;
            let mut in_white = ch.input_white as f32;
            let mut out_black = ch.output_black as f32;
            let mut out_white = ch.output_white as f32;
            ui.horizontal(|ui| {
                let pal = active_palette(ui.ctx());
                ui.label(egui::RichText::new("In").size(11.0).color(pal.text_muted));
                ui.add(
                    egui::DragValue::new(&mut in_black)
                        .range(0.0..=253.0)
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .on_hover_text("Input Black (0–253)");
                ui.with_layout(
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| {
                        ui.add(
                            egui::DragValue::new(&mut ch.gamma)
                                .range(0.1..=9.99)
                                .speed(0.02)
                                .fixed_decimals(2),
                        )
                        .on_hover_text("Midtone Gamma (0.10–9.99)");
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::DragValue::new(&mut in_white)
                            .range(2.0..=255.0)
                            .speed(1.0)
                            .fixed_decimals(0),
                    )
                    .on_hover_text("Input White (2–255)");
                });
            });
            ui.add_space(4.0);
            draw_interactive_levels_output_bar(ui, ch);
            ui.horizontal(|ui| {
                let pal = active_palette(ui.ctx());
                ui.label(egui::RichText::new("Out").size(11.0).color(pal.text_muted));
                ui.add(
                    egui::DragValue::new(&mut out_black)
                        .range(0.0..=255.0)
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .on_hover_text("Output Black (0–255)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::DragValue::new(&mut out_white)
                            .range(0.0..=255.0)
                            .speed(1.0)
                            .fixed_decimals(0),
                    )
                    .on_hover_text("Output White (0–255)");
                });
            });
            ch.input_black = in_black.round().clamp(0.0, 253.0) as u8;
            ch.input_white = in_white
                .round()
                .clamp((ch.input_black as f32 + 2.0).min(255.0), 255.0)
                as u8;
            ch.gamma = ch.gamma.clamp(0.1, 9.99);
            ch.output_black = out_black.round().clamp(0.0, 255.0) as u8;
            ch.output_white = out_white.round().clamp(0.0, 255.0) as u8;
        }
        AdjustmentSpec::Curves {
            rgb,
            red,
            green,
            blue,
        } => {
            let active_pts = match *channel_idx {
                1 => red,
                2 => green,
                3 => blue,
                _ => rgb,
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                egui::ComboBox::from_id_salt("adj_curves_channel")
                    .width(70.0)
                    .selected_text(channel_name(*channel_idx))
                    .show_ui(ui, |ui| {
                        for (idx, name) in ["RGB", "Red", "Green", "Blue"].iter().enumerate() {
                            ui.selectable_value(channel_idx, idx, *name);
                        }
                    });
                egui::ComboBox::from_id_salt("adj_curves_preset")
                    .width(86.0)
                    .selected_text("Preset")
                    .show_ui(ui, |ui| {
                        if ui.button("Default (Linear)").clicked() {
                            *active_pts =
                                vec![CurvePoint { x: 0.0, y: 0.0 }, CurvePoint { x: 1.0, y: 1.0 }];
                        }
                        if ui.button("Medium Contrast").clicked() {
                            *active_pts = vec![
                                CurvePoint { x: 0.0, y: 0.0 },
                                CurvePoint { x: 0.25, y: 0.18 },
                                CurvePoint { x: 0.75, y: 0.82 },
                                CurvePoint { x: 1.0, y: 1.0 },
                            ];
                        }
                        if ui.button("Strong Contrast").clicked() {
                            *active_pts = vec![
                                CurvePoint { x: 0.0, y: 0.0 },
                                CurvePoint { x: 0.25, y: 0.12 },
                                CurvePoint { x: 0.75, y: 0.88 },
                                CurvePoint { x: 1.0, y: 1.0 },
                            ];
                        }
                        if ui.button("Lighter").clicked() {
                            *active_pts = vec![
                                CurvePoint { x: 0.0, y: 0.0 },
                                CurvePoint { x: 0.5, y: 0.65 },
                                CurvePoint { x: 1.0, y: 1.0 },
                            ];
                        }
                        if ui.button("Darker").clicked() {
                            *active_pts = vec![
                                CurvePoint { x: 0.0, y: 0.0 },
                                CurvePoint { x: 0.5, y: 0.35 },
                                CurvePoint { x: 1.0, y: 1.0 },
                            ];
                        }
                        if ui.button("Negative").clicked() {
                            *active_pts =
                                vec![CurvePoint { x: 0.0, y: 1.0 }, CurvePoint { x: 1.0, y: 0.0 }];
                        }
                    });
                render_tone_eyedropper_strip(ui, active_eyedropper);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("Reset").min_size(Vec2::new(46.0, 24.0)))
                        .clicked()
                    {
                        *active_pts =
                            vec![CurvePoint { x: 0.0, y: 0.0 }, CurvePoint { x: 1.0, y: 1.0 }];
                    }
                });
            });
            ui.add_space(6.0);
            draw_interactive_curve_graph(ui, hist, *channel_idx, active_pts);
        }
        AdjustmentSpec::BlackAndWhite {
            reds,
            yellows,
            greens,
            cyans,
            blues,
            magentas,
            ..
        } => {
            for (label, id, val, def) in [
                ("Reds", "adj_bw_r", reds, 40.0),
                ("Yellows", "adj_bw_y", yellows, 60.0),
                ("Greens", "adj_bw_g", greens, 40.0),
                ("Cyans", "adj_bw_c", cyans, 60.0),
                ("Blues", "adj_bw_b", blues, 20.0),
                ("Magentas", "adj_bw_m", magentas, 80.0),
            ] {
                setting_row(ui, label, |ui, w| {
                    ui.set_width(w);
                    labeled_scrubber(
                        ui,
                        val,
                        &ScrubberSpec {
                            id_salt: id,
                            label: "",
                            min: -200.0,
                            max: 300.0,
                            default_value: def,
                            step: 1.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                });
            }
        }
        AdjustmentSpec::Threshold { level } => {
            let mut lv = *level as f32;
            setting_row(ui, "Level", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut lv,
                    &ScrubberSpec {
                        id_salt: "adj_thr_lv",
                        label: "",
                        min: 1.0,
                        max: 255.0,
                        default_value: 128.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            *level = lv.round().clamp(1.0, 255.0) as u8;
        }
        AdjustmentSpec::Posterize { levels } => {
            let mut lv = *levels as f32;
            setting_row(ui, "Levels", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut lv,
                    &ScrubberSpec {
                        id_salt: "adj_post_lv",
                        label: "",
                        min: 2.0,
                        max: 64.0,
                        default_value: 4.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            *levels = lv.round().clamp(2.0, 64.0) as u8;
        }
        AdjustmentSpec::Invert | AdjustmentSpec::Desaturate => {
            ui.label(
                egui::RichText::new("Ready to apply to active layer.").color(pal.text_secondary),
            );
        }
    }
}

/// Renders the active Filter modal (Rules #15–#16). Returns `true` if modal should remain open.
pub fn render_filter_modal(
    ctx: &egui::Context,
    doc: &DocumentSummary,
    modal: &mut FilterModalState,
    intents: &mut Vec<EditorUiIntent>,
) -> bool {
    let active_layer = doc
        .active_layer_id
        .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
    let can_confirm = if let Some(layer) = active_layer {
        if layer.locked {
            false
        } else if doc.active_edit_target == LayerEditTarget::Mask {
            layer.has_mask && modal.spec.supports_mask_target()
        } else {
            layer.kind == LayerKind::Raster
        }
    } else {
        false
    };

    let live_preview = modal.live_preview;
    let live_preview_btn = DialogFooterButton::new(
        DialogAction::Extra(1),
        "Live Preview",
        ButtonVariant::Secondary,
    )
    .with_icon(Some(if live_preview {
        Icon::Eye
    } else {
        Icon::EyeOff
    }))
    .with_selected(live_preview);
    let apply_btn = DialogFooterButton::new(DialogAction::Ok, "Apply", ButtonVariant::Primary)
        .with_enabled(can_confirm);
    let cancel_btn =
        DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary);
    let footer = DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn]);

    let title = modal.spec.label().to_owned();
    let mut open = true;
    let out = modal_dialog_with_footer_opts(
        ctx,
        &title,
        360.0,
        &mut open,
        &footer,
        ModalDialogOptions {
            id_salt: Some("editor_filter_modal"),
            fixed_height: None,
            auto_fit_height: true,
            transparent_backdrop: true,
        },
        |ui| {
            let cur_label = modal.spec.label();
            let mut switched_to_adj: Option<AdjustmentSpec> = None;
            setting_row(ui, "Filter", |ui, w| {
                egui::ComboBox::from_id_salt("all_filters_flt_selector")
                    .width(w)
                    .selected_text(cur_label)
                    .show_ui(ui, |ui| {
                        for entry in ALL_FILTER_CATALOG {
                            let selected = entry.label == cur_label;
                            let display = format!("{} — {}", entry.group, entry.label);
                            if ui.selectable_label(selected, display).clicked() && !selected {
                                match (entry.default_kind)() {
                                    CatalogFilterKind::Filter(next_flt) => {
                                        modal.spec = next_flt;
                                    }
                                    CatalogFilterKind::Adjustment(next_adj) => {
                                        switched_to_adj = Some(next_adj);
                                    }
                                }
                            }
                        }
                    });
            });
            ui.separator();
            render_filter_body(ui, &mut modal.spec);
            if let Some(next_adj) = switched_to_adj {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(next_adj));
            }
        },
    );

    match out.and_then(|o| o.action) {
        Some(DialogAction::Extra(1)) => {
            modal.live_preview = !modal.live_preview;
            true
        }
        Some(DialogAction::Ok) if can_confirm => {
            intents.push(EditorUiIntent::ApplyFilter(modal.spec.clone()));
            false
        }
        Some(DialogAction::Cancel) => false,
        _ => open,
    }
}

fn render_filter_body(ui: &mut egui::Ui, spec: &mut FilterSpec) {
    match spec {
        FilterSpec::GaussianBlur { radius } | FilterSpec::HighPass { radius } => {
            setting_row(ui, "Radius", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    radius,
                    &ScrubberSpec {
                        id_salt: "flt_gauss_radius",
                        label: "",
                        min: 0.1,
                        max: 100.0,
                        default_value: 3.0,
                        step: 0.2,
                        decimals: 1,
                        suffix: " px",
                    },
                );
            });
        }
        FilterSpec::BoxBlur { radius } => {
            let mut r = *radius as f32;
            setting_row(ui, "Radius", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut r,
                    &ScrubberSpec {
                        id_salt: "flt_box_radius",
                        label: "",
                        min: 1.0,
                        max: 100.0,
                        default_value: 3.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: " px",
                    },
                );
            });
            *radius = r.round().clamp(1.0, 100.0) as u32;
        }
        FilterSpec::MotionBlur {
            angle_deg,
            distance,
        } => {
            setting_row(ui, "Angle", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    angle_deg,
                    &ScrubberSpec {
                        id_salt: "flt_motion_angle",
                        label: "",
                        min: -180.0,
                        max: 180.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "°",
                    },
                );
            });
            setting_row(ui, "Distance", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    distance,
                    &ScrubberSpec {
                        id_salt: "flt_motion_dist",
                        label: "",
                        min: 1.0,
                        max: 200.0,
                        default_value: 12.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: " px",
                    },
                );
            });
        }
        FilterSpec::UnsharpMask {
            amount,
            radius,
            threshold,
        } => {
            setting_row(ui, "Amount", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    amount,
                    &ScrubberSpec {
                        id_salt: "flt_usm_amt",
                        label: "",
                        min: 1.0,
                        max: 500.0,
                        default_value: 100.0,
                        step: 5.0,
                        decimals: 0,
                        suffix: "%",
                    },
                );
            });
            setting_row(ui, "Radius", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    radius,
                    &ScrubberSpec {
                        id_salt: "flt_usm_rad",
                        label: "",
                        min: 0.1,
                        max: 50.0,
                        default_value: 2.0,
                        step: 0.2,
                        decimals: 1,
                        suffix: " px",
                    },
                );
            });
            let mut thr = *threshold as f32;
            setting_row(ui, "Threshold", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut thr,
                    &ScrubberSpec {
                        id_salt: "flt_usm_thr",
                        label: "",
                        min: 0.0,
                        max: 255.0,
                        default_value: 0.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            *threshold = thr.round().clamp(0.0, 255.0) as u8;
        }
        FilterSpec::Sharpen { strength } => {
            let mut pct = *strength * 100.0;
            setting_row(ui, "Strength", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut pct,
                    &ScrubberSpec {
                        id_salt: "flt_sharpen_str",
                        label: "",
                        min: 10.0,
                        max: 300.0,
                        default_value: 100.0,
                        step: 5.0,
                        decimals: 0,
                        suffix: "%",
                    },
                );
            });
            *strength = (pct / 100.0).clamp(0.1, 3.0);
        }
        FilterSpec::AddNoise {
            amount,
            gaussian,
            monochromatic,
            seed,
        } => {
            setting_row(ui, "Amount", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    amount,
                    &ScrubberSpec {
                        id_salt: "flt_noise_amt",
                        label: "",
                        min: 0.5,
                        max: 200.0,
                        default_value: 15.0,
                        step: 1.0,
                        decimals: 1,
                        suffix: "%",
                    },
                );
            });
            setting_row(ui, "Distribution", |ui, w| {
                let idx = if *gaussian { 0 } else { 1 };
                let seg = segmented_control_sized(
                    ui,
                    &[
                        SegmentOption {
                            id: "noise-gauss",
                            label: "Gaussian",
                            icon: None,
                            tooltip: "Gaussian distribution",
                        },
                        SegmentOption {
                            id: "noise-unif",
                            label: "Uniform",
                            icon: None,
                            tooltip: "Uniform distribution",
                        },
                    ],
                    idx,
                    w,
                    DesignTokens::CONTROL_HEIGHT,
                );
                if let Some(new_idx) = seg.clicked_index {
                    *gaussian = new_idx == 0;
                }
            });
            setting_toggle_row(ui, "Monochromatic", monochromatic, "flt_noise_mono");
            setting_row(ui, "Seed", |ui, w| {
                ui.horizontal(|ui| {
                    ui.set_width(w);
                    ui.label(format!("{seed}"));
                    if ui.button("Randomize").clicked() {
                        *seed = seed
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                    }
                });
            });
        }
        FilterSpec::Median { radius } => {
            let mut r = *radius as f32;
            setting_row(ui, "Radius", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut r,
                    &ScrubberSpec {
                        id_salt: "flt_median_rad",
                        label: "",
                        min: 1.0,
                        max: 12.0,
                        default_value: 2.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: " px",
                    },
                );
            });
            *radius = r.round().clamp(1.0, 12.0) as u32;
        }
        FilterSpec::Mosaic { cell_size } => {
            let mut cs = *cell_size as f32;
            setting_row(ui, "Cell Size", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    &mut cs,
                    &ScrubberSpec {
                        id_salt: "flt_mosaic_cs",
                        label: "",
                        min: 2.0,
                        max: 128.0,
                        default_value: 8.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: " px",
                    },
                );
            });
            *cell_size = cs.round().clamp(2.0, 128.0) as u32;
        }
        FilterSpec::Vignette {
            amount,
            midpoint,
            feather,
        } => {
            setting_row(ui, "Amount", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    amount,
                    &ScrubberSpec {
                        id_salt: "flt_vig_amt",
                        label: "",
                        min: -100.0,
                        max: 100.0,
                        default_value: -35.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "",
                    },
                );
            });
            setting_row(ui, "Midpoint", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    midpoint,
                    &ScrubberSpec {
                        id_salt: "flt_vig_mid",
                        label: "",
                        min: 0.0,
                        max: 100.0,
                        default_value: 50.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "%",
                    },
                );
            });
            setting_row(ui, "Feather", |ui, w| {
                ui.set_width(w);
                labeled_scrubber(
                    ui,
                    feather,
                    &ScrubberSpec {
                        id_salt: "flt_vig_fth",
                        label: "",
                        min: 1.0,
                        max: 100.0,
                        default_value: 50.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "%",
                    },
                );
            });
        }
    }
}

fn channel_name(idx: usize) -> &'static str {
    match idx {
        1 => "Red",
        2 => "Green",
        3 => "Blue",
        _ => "RGB",
    }
}

fn channel_color(idx: usize, fallback: Color32) -> Color32 {
    match idx {
        1 => Color32::from_rgb(235, 85, 85),
        2 => Color32::from_rgb(80, 210, 110),
        3 => Color32::from_rgb(90, 155, 245),
        _ => fallback,
    }
}

fn draw_histogram_in_rect(
    painter: &egui::Painter,
    rect: Rect,
    hist: Option<&ImageHistogram>,
    channel_idx: usize,
    fill_color: Color32,
) {
    let Some(h) = hist.filter(|h| h.total_pixels > 0) else {
        return;
    };
    let bins = match channel_idx {
        1 => &h.r,
        2 => &h.g,
        3 => &h.b,
        _ => &h.luma,
    };
    let max_bin = bins.iter().copied().max().unwrap_or(1).max(1) as f32;
    let w = rect.width();
    let h_px = rect.height();
    for (i, &cnt) in bins.iter().enumerate() {
        if cnt == 0 {
            continue;
        }
        let norm = (cnt as f32 / max_bin).sqrt().clamp(0.0, 1.0);
        let x0 = rect.left() + (i as f32 / 256.0) * w;
        let x1 = rect.left() + ((i + 1) as f32 / 256.0) * w;
        let y0 = rect.bottom() - norm * h_px * 0.92;
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(x0, y0),
                Pos2::new(x1.max(x0 + 1.0), rect.bottom()),
            ),
            0.0,
            fill_color,
        );
    }
}

fn apply_auto_levels_channel(
    hist: &ImageHistogram,
    channel_idx: usize,
    ch: &mut LevelsChannelSpec,
) {
    if hist.total_pixels == 0 {
        return;
    }
    let bins = match channel_idx {
        1 => &hist.r,
        2 => &hist.g,
        3 => &hist.b,
        _ => &hist.luma,
    };
    let clip = ((hist.total_pixels as f64) * 0.005).max(1.0) as u64;
    let mut acc = 0u64;
    let mut lo = 0u8;
    for (i, &c) in bins.iter().enumerate() {
        acc = acc.saturating_add(c);
        if acc >= clip {
            lo = i as u8;
            break;
        }
    }
    acc = 0;
    let mut hi = 255u8;
    for (i, &c) in bins.iter().enumerate().rev() {
        acc = acc.saturating_add(c);
        if acc >= clip {
            hi = i as u8;
            break;
        }
    }
    if hi <= lo.saturating_add(1) {
        lo = 0;
        hi = 255;
    }
    ch.input_black = lo.min(253);
    ch.input_white = hi.max(ch.input_black.saturating_add(2));
    ch.gamma = 1.0;
}

fn draw_level_triangle(
    painter: &egui::Painter,
    tip: Pos2,
    size: f32,
    fill: Color32,
    stroke: Color32,
) {
    let pts = vec![
        tip,
        Pos2::new(tip.x - size * 0.55, tip.y + size),
        Pos2::new(tip.x + size * 0.55, tip.y + size),
    ];
    painter.add(egui::Shape::convex_polygon(
        pts,
        fill,
        Stroke::new(1.2, stroke),
    ));
}

fn draw_interactive_levels_histogram(
    ui: &mut egui::Ui,
    hist: Option<&ImageHistogram>,
    channel_idx: usize,
    ch: &mut LevelsChannelSpec,
    hist_height: f32,
) {
    let pal = active_palette(ui.ctx());
    let width = ui.available_width();
    let handle_h = 16.0;
    let total_h = hist_height + handle_h;
    let (outer, resp) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::click_and_drag());
    let hist_rect = Rect::from_min_max(
        outer.min,
        Pos2::new(outer.right(), outer.top() + hist_height),
    );
    let pad = 6.0;
    let track_l = outer.left() + pad;
    let track_r = (outer.right() - pad).max(track_l + 1.0);
    let track_w = track_r - track_l;
    let val_to_x = |v: f32| track_l + (v.clamp(0.0, 255.0) / 255.0) * track_w;
    let x_to_val = |x: f32| ((x - track_l) / track_w).clamp(0.0, 1.0) * 255.0;

    let ib = ch.input_black as f32;
    let iw = (ch.input_white as f32).max(ib + 2.0);
    let gamma = ch.gamma.clamp(0.1, 9.99);
    // Standard Photoshop midtone handle position: t = 0.5^(1/gamma)
    let mid_t = 0.5_f32.powf(1.0 / gamma).clamp(0.02, 0.98);
    let mid_v = ib + (iw - ib) * mid_t;

    let x_b = val_to_x(ib);
    let x_m = val_to_x(mid_v);
    let x_w = val_to_x(iw);

    let drag_id = ui.scope_id().with("levels_in_drag");
    let mut active_drag: Option<u8> = ui.data_mut(|d| d.get_temp(drag_id));
    if (resp.drag_started() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let d_b = (pos.x - x_b).abs();
        let d_m = (pos.x - x_m).abs();
        let d_w = (pos.x - x_w).abs();
        let picked = if d_b <= d_m && d_b <= d_w {
            0u8
        } else if d_w <= d_m {
            2u8
        } else {
            1u8
        };
        active_drag = Some(picked);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(which) = active_drag
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let v = x_to_val(pos.x);
        match which {
            0 => {
                ch.input_black = v.round().clamp(0.0, (iw - 2.0).max(0.0)) as u8;
            }
            2 => {
                ch.input_white = v.round().clamp((ib + 2.0).min(255.0), 255.0) as u8;
            }
            _ => {
                let t = ((v - ib) / (iw - ib).max(2.0)).clamp(0.01, 0.99);
                ch.gamma = (0.5_f32.ln() / t.ln()).clamp(0.1, 9.99);
            }
        }
    }
    if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
        active_drag = None;
    }
    ui.data_mut(|d| {
        if let Some(w) = active_drag {
            d.insert_temp(drag_id, w);
        } else {
            d.remove::<u8>(drag_id);
        }
    });

    // Recompute visual handle positions after potential drag update
    let ib2 = ch.input_black as f32;
    let iw2 = (ch.input_white as f32).max(ib2 + 2.0);
    let mid_v2 = ib2
        + (iw2 - ib2)
            * 0.5_f32
                .powf(1.0 / ch.gamma.clamp(0.1, 9.99))
                .clamp(0.02, 0.98);
    let xb = val_to_x(ib2);
    let xm = val_to_x(mid_v2);
    let xw = val_to_x(iw2);

    let painter = ui.painter_at(outer);
    painter.rect_filled(hist_rect, 4.0, pal.bg_canvas);
    let base_col = channel_color(channel_idx, pal.text_primary);
    let fill_col = Color32::from_rgba_unmultiplied(base_col.r(), base_col.g(), base_col.b(), 115);
    draw_histogram_in_rect(&painter, hist_rect, hist, channel_idx, fill_col);
    // Vertical guides inside histogram
    let guide_col = Color32::from_rgba_unmultiplied(
        pal.text_secondary.r(),
        pal.text_secondary.g(),
        pal.text_secondary.b(),
        95,
    );
    for gx in [xb, xm, xw] {
        painter.line_segment(
            [
                Pos2::new(gx, hist_rect.top() + 1.0),
                Pos2::new(gx, hist_rect.bottom() - 1.0),
            ],
            Stroke::new(1.0, guide_col),
        );
    }
    painter.rect_stroke(
        hist_rect,
        4.0,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    // Draggable triangular handles below histogram
    let tip_y = hist_rect.bottom() + 1.0;
    draw_level_triangle(
        &painter,
        Pos2::new(xb, tip_y),
        11.0,
        Color32::from_rgb(24, 24, 28),
        pal.text_primary,
    );
    draw_level_triangle(
        &painter,
        Pos2::new(xm, tip_y),
        11.0,
        Color32::from_rgb(138, 138, 145),
        pal.text_primary,
    );
    draw_level_triangle(
        &painter,
        Pos2::new(xw, tip_y),
        11.0,
        Color32::from_rgb(245, 245, 248),
        pal.border_strong,
    );
}

fn draw_interactive_levels_output_bar(ui: &mut egui::Ui, ch: &mut LevelsChannelSpec) {
    let pal = active_palette(ui.ctx());
    let width = ui.available_width();
    let bar_h = 12.0;
    let handle_h = 14.0;
    let (outer, resp) =
        ui.allocate_exact_size(Vec2::new(width, bar_h + handle_h), Sense::click_and_drag());
    let pad = 6.0;
    let track_l = outer.left() + pad;
    let track_r = (outer.right() - pad).max(track_l + 1.0);
    let track_w = track_r - track_l;
    let val_to_x = |v: f32| track_l + (v.clamp(0.0, 255.0) / 255.0) * track_w;
    let x_to_val = |x: f32| ((x - track_l) / track_w).clamp(0.0, 1.0) * 255.0;

    let x_ob = val_to_x(ch.output_black as f32);
    let x_ow = val_to_x(ch.output_white as f32);

    let drag_id = ui.scope_id().with("levels_out_drag");
    let mut active_drag: Option<u8> = ui.data_mut(|d| d.get_temp(drag_id));
    if (resp.drag_started() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let picked = if (pos.x - x_ob).abs() <= (pos.x - x_ow).abs() {
            0u8
        } else {
            1u8
        };
        active_drag = Some(picked);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(which) = active_drag
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let v = x_to_val(pos.x).round().clamp(0.0, 255.0) as u8;
        if which == 0 {
            ch.output_black = v;
        } else {
            ch.output_white = v;
        }
    }
    if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
        active_drag = None;
    }
    ui.data_mut(|d| {
        if let Some(w) = active_drag {
            d.insert_temp(drag_id, w);
        } else {
            d.remove::<u8>(drag_id);
        }
    });

    let bar_rect = Rect::from_min_max(
        Pos2::new(track_l, outer.top()),
        Pos2::new(track_r, outer.top() + bar_h),
    );
    let painter = ui.painter_at(outer);
    let steps = 32usize;
    for s in 0..steps {
        let t0 = s as f32 / steps as f32;
        let t1 = (s + 1) as f32 / steps as f32;
        let lum = ((t0 + t1) * 0.5 * 255.0).round() as u8;
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(bar_rect.left() + t0 * bar_rect.width(), bar_rect.top()),
                Pos2::new(
                    bar_rect.left() + t1 * bar_rect.width() + 0.5,
                    bar_rect.bottom(),
                ),
            ),
            0.0,
            Color32::from_gray(lum),
        );
    }
    painter.rect_stroke(
        bar_rect,
        2.0,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    let tip_y = bar_rect.bottom() + 1.0;
    draw_level_triangle(
        &painter,
        Pos2::new(val_to_x(ch.output_black as f32), tip_y),
        10.0,
        Color32::from_rgb(24, 24, 28),
        pal.text_primary,
    );
    draw_level_triangle(
        &painter,
        Pos2::new(val_to_x(ch.output_white as f32), tip_y),
        10.0,
        Color32::from_rgb(245, 245, 248),
        pal.border_strong,
    );
}

fn render_tone_eyedropper_strip(ui: &mut egui::Ui, active: &mut Option<ToneEyedropper>) {
    let pal = active_palette(ui.ctx());
    let specs = [
        (
            ToneEyedropper::Black,
            Color32::from_rgb(20, 20, 24),
            "Set Black Point (click on image)",
        ),
        (
            ToneEyedropper::Gray,
            Color32::from_rgb(134, 134, 140),
            "Set Gray Point / White Balance (click on image)",
        ),
        (
            ToneEyedropper::White,
            Color32::from_rgb(244, 244, 248),
            "Set White Point (click on image)",
        ),
    ];
    for (kind, swatch, tip) in specs {
        let is_on = *active == Some(kind);
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
        let bg = if is_on {
            pal.accent.gamma_multiply(0.24)
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            pal.bg_elevated
        };
        let border = if is_on { pal.accent } else { pal.border };
        ui.painter().rect_filled(rect, 4.0, bg);
        ui.painter().rect_stroke(
            rect,
            4.0,
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        // Compact eyedropper swatch badge
        let inner = rect.shrink(6.0);
        ui.painter().rect_filled(inner, 2.0, swatch);
        ui.painter().rect_stroke(
            inner,
            2.0,
            Stroke::new(1.0, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        if resp.on_hover_text(tip).clicked() {
            *active = if is_on { None } else { Some(kind) };
        }
    }
}

fn draw_interactive_curve_graph(
    ui: &mut egui::Ui,
    hist: Option<&ImageHistogram>,
    channel_idx: usize,
    points: &mut Vec<CurvePoint>,
) {
    let pal = active_palette(ui.ctx());
    if points.len() < 2 {
        *points = vec![CurvePoint { x: 0.0, y: 0.0 }, CurvePoint { x: 1.0, y: 1.0 }];
    }
    let w = ui.available_width().max(180.0);
    let default_h = (w * 0.80).clamp(220.0, 520.0);
    let avail_h = ui.available_height();
    let h = if avail_h.is_finite() && (180.0..=900.0).contains(&avail_h) {
        // Stretch to fill user-resized height while keeping initial auto-fit proportional to width.
        if avail_h > default_h + 16.0 && avail_h < 720.0 {
            avail_h
        } else {
            default_h
        }
    } else {
        default_h
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, pal.bg_canvas);

    // Background histogram
    let line_col = channel_color(channel_idx, pal.text_primary);
    let hist_col = Color32::from_rgba_unmultiplied(line_col.r(), line_col.g(), line_col.b(), 60);
    draw_histogram_in_rect(&painter, rect, hist, channel_idx, hist_col);

    // 4x4 grid + identity diagonal
    let grid_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 45));
    for step in 1..4 {
        let t = step as f32 / 4.0;
        let x = rect.left() + t * rect.width();
        let y = rect.top() + t * rect.height();
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid_stroke,
        );
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid_stroke,
        );
    }
    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.top()),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(160, 160, 160, 70)),
    );

    // Pointer interaction: drag existing point, click to add, secondary-click to remove interior point.
    let drag_id = ui.scope_id().with("curve_drag_idx");
    let mut active_drag: Option<usize> = ui.data_mut(|d| d.get_temp(drag_id));

    let to_screen = |pt: CurvePoint| -> Pos2 {
        Pos2::new(
            rect.left() + pt.x.clamp(0.0, 1.0) * rect.width(),
            rect.bottom() - pt.y.clamp(0.0, 1.0) * rect.height(),
        )
    };
    let from_screen = |pos: Pos2| -> CurvePoint {
        CurvePoint {
            x: ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
            y: ((rect.bottom() - pos.y) / rect.height()).clamp(0.0, 1.0),
        }
    };

    if resp.secondary_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
        && points.len() > 2
        && let Some((idx, _)) = points
            .iter()
            .enumerate()
            .skip(1)
            .take(points.len().saturating_sub(2))
            .min_by(|(_, a), (_, b)| {
                to_screen(**a)
                    .distance(pos)
                    .total_cmp(&to_screen(**b).distance(pos))
            })
        && to_screen(points[idx]).distance(pos) <= 14.0
    {
        points.remove(idx);
    }

    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let nearest = points.iter().enumerate().min_by(|(_, a), (_, b)| {
            to_screen(**a)
                .distance(pos)
                .total_cmp(&to_screen(**b).distance(pos))
        });
        if let Some((idx, pt)) = nearest
            && to_screen(*pt).distance(pos) <= 14.0
        {
            active_drag = Some(idx);
        } else if points.len() < 16 {
            let new_pt = from_screen(pos);
            points.push(new_pt);
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
            active_drag = points
                .iter()
                .position(|p| (p.x - new_pt.x).abs() < 1e-4 && (p.y - new_pt.y).abs() < 1e-4);
        }
    }

    if resp.dragged()
        && let Some(idx) = active_drag
        && let Some(pos) = resp.interact_pointer_pos()
        && idx < points.len()
    {
        let mut np = from_screen(pos);
        if idx == 0 {
            np.x =
                np.x.min(points.get(1).map(|p| p.x - 0.02).unwrap_or(0.0))
                    .max(0.0);
        } else if idx + 1 == points.len() {
            np.x = np.x.max(points[idx - 1].x + 0.02).min(1.0);
        } else {
            let min_x = points[idx - 1].x + 0.02;
            let max_x = points[idx + 1].x - 0.02;
            np.x = np.x.clamp(min_x, max_x);
        }
        points[idx] = np;
    }

    if resp.drag_stopped() {
        active_drag = None;
    }
    ui.data_mut(|d| {
        if let Some(idx) = active_drag {
            d.insert_temp(drag_id, idx);
        } else {
            d.remove::<usize>(drag_id);
        }
    });

    // Draw Fritsch-Carlson spline curve
    let lut = build_curve_lut(points);
    let mut curve_pts = Vec::with_capacity(65);
    for step in 0..=64 {
        let i = (step * 255) / 64;
        let x = i as f32 / 255.0;
        let y = lut[i] as f32 / 255.0;
        curve_pts.push(to_screen(CurvePoint { x, y }));
    }
    painter.add(egui::Shape::line(curve_pts, Stroke::new(2.0, line_col)));

    // Draw control point handles
    for (idx, pt) in points.iter().enumerate() {
        let sp = to_screen(*pt);
        let fill = if active_drag == Some(idx) {
            pal.accent
        } else {
            pal.bg_elevated
        };
        painter.circle_filled(sp, 5.0, fill);
        painter.circle_stroke(sp, 5.0, Stroke::new(1.5, line_col));
    }

    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, pal.border_strong),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_filter_catalog_covers_every_adjustment_and_spatial_filter_uniquely() {
        let mut ids = HashSet::new();
        let mut adj_count = 0usize;
        let mut flt_count = 0usize;
        for entry in ALL_FILTER_CATALOG {
            assert!(!entry.label.is_empty());
            assert!(ids.insert(entry.id), "duplicate catalog id: {}", entry.id);
            match (entry.default_kind)() {
                CatalogFilterKind::Adjustment(spec) => {
                    assert!(entry.is_adjustment);
                    assert_eq!(spec.label(), entry.label);
                    adj_count += 1;
                }
                CatalogFilterKind::Filter(spec) => {
                    assert!(!entry.is_adjustment);
                    assert_eq!(spec.label(), entry.label);
                    flt_count += 1;
                }
            }
        }
        assert_eq!(
            adj_count, 12,
            "all 12 adjustments must be in ALL_FILTER_CATALOG"
        );
        assert_eq!(
            flt_count, 10,
            "all 10 spatial filters must be in ALL_FILTER_CATALOG"
        );
    }
}
