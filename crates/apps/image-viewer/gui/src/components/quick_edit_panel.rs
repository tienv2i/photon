//! Quick Edit sidebar body.
//!
//! Three *independent tool sections*, each with its own `Apply` so one tool's staged values never
//! leak into another:
//!
//! * **Transform** — icon-only row (`⟲ 90°`, `⟳ 90°`, `180°`, `Flip H`, `Flip V`, `Reset`). These
//!   are one-click operations: pressing one applies **immediately**, there is nothing to stage.
//! * **Crop** — `X` / `Y` offsets plus the shared [`width_height_ratio`] binder and aspect +
//!   pixel presets. `Apply Crop` commits just the crop step.
//! * **Resize** — the shared binder, block-aligned pixel presets, and a resample filter row.
//!   `Apply Resize` commits just the resize step.
//!
//! Nothing here writes to the source file: every Apply pushes a step onto the core's undo stack,
//! and only Export / Print / Save As ever produce a new file.

use comp_egui_kit::size_binding::SizeBindingNode;
use comp_egui_kit::size_presets::{
    RATIO_PRESETS, fit_ratio_to_grid, lora_presets_for, lora_tier_for,
};
use comp_egui_kit::{
    ButtonVariant, DesignTokens, Icon, SegmentOption, SizeBinding, SizeUnit, active_palette,
    button, icon_button, section_heading, segmented_control_sized, width_height_ratio,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Align, RichText, Ui, Vec2};
use viewer_protocol::{ViewerEditOp, ViewerEditState, ViewerResample};

use super::ViewerUiIntent;

/// Which tool section a `ViewerUiIntent` came from, so anchors stay attached to their tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTool {
    #[allow(dead_code)]
    Transform,
    Crop,
    Resize,
}

#[allow(dead_code)] // retained for callers that classify committed stack entries
impl EditTool {
    pub fn of_op(op: &ViewerEditOp) -> Self {
        match op {
            ViewerEditOp::Rotate { .. }
            | ViewerEditOp::FlipHorizontal
            | ViewerEditOp::FlipVertical => Self::Transform,
            ViewerEditOp::Crop { .. } => Self::Crop,
            ViewerEditOp::Resize { .. } => Self::Resize,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Transform => "Transform",
            Self::Crop => "Crop",
            Self::Resize => "Resize",
        }
    }
}

/// Staged crop values, kept separate from resize so the two tools never interfere.
#[derive(Debug, Clone, PartialEq)]
pub struct CropDraft {
    pub enabled: bool,
    /// Normalized left edge (`0..=1`).
    pub x: f32,
    /// Normalized top edge (`0..=1`).
    pub y: f32,
    /// Normalized width (`0..=1`), derived from the binder.
    pub width: f32,
    /// Normalized height (`0..=1`), derived from the binder.
    pub height: f32,
}

impl Default for CropDraft {
    fn default() -> Self {
        Self {
            enabled: false,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }
    }
}

impl CropDraft {
    pub fn is_modified(&self) -> bool {
        self.enabled && (self.x > 0.0 || self.y > 0.0 || self.width < 1.0 || self.height < 1.0)
    }

    fn op(&self) -> Option<ViewerEditOp> {
        self.is_modified().then_some(ViewerEditOp::Crop {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        })
    }

    /// Keep the rect inside `0..=1`.
    fn clamp(&mut self) {
        self.width = self.width.clamp(0.01, 1.0);
        self.height = self.height.clamp(0.01, 1.0);
        self.x = self.x.clamp(0.0, (1.0 - self.width).max(0.0));
        self.y = self.y.clamp(0.0, (1.0 - self.height).max(0.0));
    }

    /// Project pixel dimensions onto normalized fractions of the source.
    fn set_pixels(&mut self, width_px: u32, height_px: u32, source: [u32; 2]) {
        let [sw, sh] = [source[0].max(1), source[1].max(1)];
        self.width = (width_px as f32 / sw as f32).clamp(0.01, 1.0);
        self.height = (height_px as f32 / sh as f32).clamp(0.01, 1.0);
        self.clamp();
    }

    fn pixels(&self, source: [u32; 2]) -> [u32; 2] {
        [
            ((self.width * source[0] as f32).round() as u32).max(1),
            ((self.height * source[1] as f32).round() as u32).max(1),
        ]
    }
}

/// Staged resize values.
#[derive(Debug, Clone, PartialEq)]
pub struct ResizeDraft {
    pub binding: SizeBinding,
    pub resample: ViewerResample,
    /// Which LoRA bucket table the preset strip is showing (`768` or `1024`).
    pub tier: u32,
}

impl Default for ResizeDraft {
    fn default() -> Self {
        Self {
            binding: SizeBinding::new(1, 1),
            resample: ViewerResample::Bicubic,
            tier: 1024,
        }
    }
}

impl ResizeDraft {
    fn op(&self, source: [u32; 2]) -> Option<ViewerEditOp> {
        let [w, h] = self.binding.pixel_size();
        ([w, h] != source).then_some(ViewerEditOp::Resize {
            width: w,
            height: h,
            resample: self.resample,
        })
    }
}

/// Panel-local staged state. Never persisted; `Apply` converts each tool to [`ViewerEditOp`]s.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuickEditDraft {
    pub crop: CropDraft,
    pub resize: ResizeDraft,
    /// `ViewerEditState::revision` this panel last observed, so an external stack change
    /// (`viewerctl edit undo`, a headless run) can clear the stale staged geometry.
    pub synced_revision: u64,
    /// Size the binder was last seeded for; a new image re-seeds it.
    pub seeded_size: Option<[u32; 2]>,
}

impl QuickEditDraft {
    /// Drop every staged value (committed stack untouched).
    pub fn clear(&mut self) {
        self.crop = CropDraft::default();
        self.resize = ResizeDraft::default();
        self.seeded_size = None;
    }

    pub fn is_modified(&self) -> bool {
        self.crop.is_modified() || self.crop.enabled || self.resize_seeded_modified()
    }

    fn resize_seeded_modified(&self) -> bool {
        self.seeded_size
            .map(|src| self.resize.op(src).is_some())
            .unwrap_or(false)
    }

    /// Seed the binder from the current source, without clobbering a value the user already typed.
    pub fn seed_source(&mut self, source: Option<[u32; 2]>) {
        let Some(source) = source else {
            return;
        };
        if self.seeded_size == Some(source) {
            return;
        }
        self.seeded_size = Some(source);
        self.resize.binding.reset(source[0], source[1]);
        if !self.crop.enabled {
            self.crop = CropDraft::default();
        }
    }

    /// Clear staged geometry when the committed stack moved behind our back.
    pub fn sync_from_state(&mut self, edit: &ViewerEditState) -> bool {
        if edit.revision == self.synced_revision {
            return false;
        }
        self.synced_revision = edit.revision;
        if !self.is_modified() {
            return false;
        }
        self.clear();
        true
    }

    /// Ops for one tool (`None` when that tool has nothing staged).
    pub fn ops_for(&self, tool: EditTool, source: Option<[u32; 2]>) -> Vec<ViewerEditOp> {
        match tool {
            EditTool::Transform => Vec::new(), // applied immediately, never staged
            EditTool::Crop => self.crop.op().into_iter().collect(),
            EditTool::Resize => source
                .and_then(|src| self.resize.op(src))
                .into_iter()
                .collect(),
        }
    }
}

/// Every staged op across all three tools, in apply order (crop before resize, since a resize after
/// a crop is the conventional pipeline).
///
/// `viewer-core` still merges the committed stack, so this is only the *uncommitted* part.
pub fn staged_ops(draft: &QuickEditDraft, source: Option<[u32; 2]>) -> Vec<ViewerEditOp> {
    let mut ops = draft.ops_for(EditTool::Crop, source);
    ops.extend(draft.ops_for(EditTool::Resize, source));
    ops
}

/// Everything the panel needs from the app for one frame.
pub struct QuickEditPanelCtx<'a> {
    pub edit: &'a ViewerEditState,
    /// Source size of the decoded frame (`None` until the image is ready).
    pub source_size: Option<[u32; 2]>,
    /// `true` while the committed preview texture is still rendering.
    pub preview_rendering: bool,
    /// Size of the committed preview on the GPU (the pixels actually on the canvas).
    pub preview_size: Option<[u32; 2]>,
    /// Last preview failure, so the panel never pretends an edit was applied.
    pub preview_error: Option<String>,
    /// `false` for containers / dual / vertical modes: Quick Edit is single-image only.
    pub single_image_mode: bool,
}

/// Render the Quick Edit body.
pub fn render_quick_edit_panel(
    ui: &mut Ui,
    draft: &mut QuickEditDraft,
    ctx: &QuickEditPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let ready = ctx.source_size.is_some();

    // Quick Edit edits *one* decoded image; in dual/vertical/container mode the canvas is showing
    // several surfaces and a crop rect has no single meaning, so the tools are disabled outright.
    if !ctx.single_image_mode {
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Quick Edit works on a single image. Switch to Single view (or open a single file) to crop and resize.",
            )
            .small()
            .color(pal.text_muted),
        );
        return;
    }

    draft.seed_source(ctx.source_size);
    draft.sync_from_state(ctx.edit);

    // ---------- Transform: icon row, applies on click ----------
    section_heading(ui, "Transform");
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut icon = |semantics: &mut SemanticCollector,
                        id: &str,
                        label: &str,
                        glyph: Icon,
                        enabled: bool| {
            let resp = icon_button(ui, glyph, false, enabled, label);
            semantics.record_response(id, "button", label, &resp, false, None);
            resp.clicked()
        };

        let mut apply: Option<Vec<ViewerEditOp>> = None;
        if icon(
            semantics,
            "btn-qe-rotate-ccw",
            "Rotate 90° Left",
            Icon::RotateLeft,
            ready,
        ) {
            apply = Some(vec![ViewerEditOp::Rotate { quarters: 3 }]);
        }
        if icon(
            semantics,
            "btn-qe-rotate-cw",
            "Rotate 90° Right",
            Icon::RotateRight,
            ready,
        ) {
            apply = Some(vec![ViewerEditOp::Rotate { quarters: 1 }]);
        }
        if icon(
            semantics,
            "btn-qe-rotate-180",
            "Rotate 180°",
            Icon::ResetRotate,
            ready,
        ) {
            apply = Some(vec![ViewerEditOp::Rotate { quarters: 2 }]);
        }
        if icon(
            semantics,
            "btn-qe-flip-h",
            "Flip Horizontal",
            Icon::FlipHorizontal,
            ready,
        ) {
            apply = Some(vec![ViewerEditOp::FlipHorizontal]);
        }
        if icon(
            semantics,
            "btn-qe-flip-v",
            "Flip Vertical",
            Icon::FlipVertical,
            ready,
        ) {
            apply = Some(vec![ViewerEditOp::FlipVertical]);
        }
        // Undo/Redo sit in the same row: they are the fastest way to back out a misclick and keep
        // the row an even 7-button grid.
        if icon(
            semantics,
            "btn-qe-undo",
            "Undo",
            Icon::Undo,
            ready && ctx.edit.can_undo(),
        ) {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::UndoEdit,
            ));
        }
        if icon(
            semantics,
            "btn-qe-redo",
            "Redo",
            Icon::Redo,
            ready && ctx.edit.can_redo(),
        ) {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::RedoEdit,
            ));
        }

        if let Some(ops) = apply {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::ApplyEdits {
                    request: viewer_protocol::ViewerEditRequest {
                        ops,
                        include_view_transform: true,
                        include_color_adjust: true,
                        color: None,
                    },
                },
            ));
        }
    });

    // ---------- Crop ----------
    tool_separator(ui);
    section_heading(ui, "Crop");
    ui.add_space(2.0);

    let source = ctx.source_size;
    let mut crop_changed = false;
    ui.horizontal(|ui| {
        let resp = ui.checkbox(&mut draft.crop.enabled, "Enable crop");
        crop_changed |= resp.changed();
        semantics.record_response(
            "chk-qe-crop",
            "checkbox",
            "Enable crop",
            &resp,
            draft.crop.enabled,
            None,
        );
        if let Some(src) = source {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let [w, h] = draft.crop.pixels(src);
                ui.label(
                    RichText::new(format!("{w} × {h} px"))
                        .small()
                        .color(pal.text_muted),
                );
            });
        }
    });

    if draft.crop.enabled {
        // X / Y offsets are normalized, so scrubbers keep working when the image changes.
        let mut x = draft.crop.x;
        let mut y = draft.crop.y;
        crop_changed |= offset_scrubber(ui, &mut x, "X offset", "qe-crop-x", source, 0);
        crop_changed |= offset_scrubber(ui, &mut y, "Y offset", "qe-crop-y", source, 1);
        draft.crop.x = x;
        draft.crop.y = y;

        // Shared width / height / ratio binder, expressed in source pixels.
        let mut binding = crop_binding(&draft.crop, source);
        let mut nodes: Vec<SizeBindingNode> = Vec::new();
        if width_height_ratio(ui, &mut binding, &mut nodes) {
            if let Some(src) = source {
                let [w, h] = binding.pixel_size();
                draft.crop.set_pixels(w, h, src);
            }
            crop_changed = true;
        }
        publish_nodes(semantics, nodes, "qe-crop");

        // Ratio presets: dropdown of aspect ratios (snapped to the LoRA 64 grid) + Free.
        ui.add_space(2.0);
        let (selected_crop_label, selected_crop_text) = if !draft.crop.is_modified() {
            ("Free", "Free".to_owned())
        } else if let Some(src) = source {
            let cur = draft.crop.pixels(src);
            RATIO_PRESETS
                .iter()
                .find(|(_, ratio)| fit_ratio_to_grid(*ratio, src) == cur)
                .map_or_else(
                    || ("Custom", format!("Custom · {}×{}", cur[0], cur[1])),
                    |(label, _)| (*label, format!("{label} · {}×{}", cur[0], cur[1])),
                )
        } else {
            ("Custom", "Custom".to_owned())
        };
        quick_edit_row(ui, "Preset", |ui, ctrl_w| {
            let combo = egui::ComboBox::from_id_salt("qe-crop-ratio-preset")
                .width(ctrl_w)
                .truncate()
                .selected_text(&selected_crop_text)
                .show_ui(ui, |ui| {
                    let is_free = selected_crop_label == "Free";
                    if ui.selectable_label(is_free, "Free").clicked() {
                        draft.crop = CropDraft {
                            enabled: draft.crop.enabled,
                            ..CropDraft::default()
                        };
                        crop_changed = true;
                    }
                    for (label, ratio) in RATIO_PRESETS {
                        let text = if let Some(src) = source {
                            let [w, h] = fit_ratio_to_grid(ratio, src);
                            format!("{label} · {w}×{h}")
                        } else {
                            label.to_owned()
                        };
                        let selected = selected_crop_label == label;
                        if ui.selectable_label(selected, text).clicked()
                            && let Some(src) = source
                        {
                            let [w, h] = fit_ratio_to_grid(ratio, src);
                            draft.crop.set_pixels(w, h, src);
                            draft.crop.x = ((src[0] - w) as f32 / src[0] as f32 * 0.5).max(0.0);
                            draft.crop.y = ((src[1] - h) as f32 / src[1] as f32 * 0.5).max(0.0);
                            crop_changed = true;
                        }
                    }
                });
            semantics.record_response(
                "combo-qe-crop-preset",
                "combobox",
                "Crop Ratio Preset",
                &combo.response,
                false,
                Some(selected_crop_label.to_owned()),
            );
        });
    }

    let crop_ops = draft.ops_for(EditTool::Crop, source);
    ui.horizontal(|ui| {
        let apply = button(
            ui,
            "Apply Crop",
            Some(Icon::Check),
            ButtonVariant::Primary,
            ready && !crop_ops.is_empty(),
        );
        semantics.record_response(
            "btn-qe-apply-crop",
            "button",
            "Apply Crop",
            &apply,
            false,
            Some(format!("ops={}", crop_ops.len())),
        );
        if apply.clicked() {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::ApplyEdits {
                    request: viewer_protocol::ViewerEditRequest {
                        ops: crop_ops.clone(),
                        include_view_transform: true,
                        include_color_adjust: true,
                        color: None,
                    },
                },
            ));
            draft.crop = CropDraft::default();
        }
        let clear = button(
            ui,
            "Cancel",
            None,
            ButtonVariant::Secondary,
            draft.crop.enabled || crop_changed,
        );
        semantics.record_response(
            "btn-qe-cancel-crop",
            "button",
            "Cancel Crop",
            &clear,
            false,
            None,
        );
        if clear.clicked() {
            draft.crop = CropDraft::default();
        }
    });

    // ---------- Resize ----------
    tool_separator(ui);
    section_heading(ui, "Resize");
    ui.add_space(2.0);

    // The binder edits `draft.resize.binding` directly, so a half-typed value survives the frame.
    let mut nodes: Vec<SizeBindingNode> = Vec::new();
    let binding_changed = width_height_ratio(ui, &mut draft.resize.binding, &mut nodes);
    publish_nodes(semantics, nodes, "qe-resize");

    // LoRA buckets: a tier switch plus the nine aspect buckets of that tier.
    ui.add_space(2.0);
    let default_tier = source.map(lora_tier_for).unwrap_or(1024);
    if draft.resize.tier != 768 && draft.resize.tier != 1024 {
        draft.resize.tier = default_tier;
    }
    quick_edit_row(ui, "LoRA", |ui, ctrl_w| {
        let tiers = [1024u32, 768];
        let options: Vec<SegmentOption> = tiers
            .iter()
            .map(|tier| SegmentOption {
                id: match tier {
                    1024 => "lora-1024",
                    _ => "lora-768",
                },
                label: match tier {
                    1024 => "1024",
                    _ => "768",
                },
                icon: None,
                tooltip: "",
            })
            .collect();
        let selected = tiers
            .iter()
            .position(|t| *t == draft.resize.tier)
            .unwrap_or(0);
        let out = segmented_control_sized(ui, &options, selected, ctrl_w, DesignTokens::CONTROL_HEIGHT);
        semantics.record_response(
            "seg-qe-lora-tier",
            "segmented",
            "LoRA bucket tier",
            &out.response,
            false,
            Some(draft.resize.tier.to_string()),
        );
        if let Some(idx) = out.clicked_index {
            draft.resize.tier = tiers[idx];
        }
    });
    ui.add_space(2.0);
    let resize_presets = lora_presets_for(draft.resize.tier, source);
    let cur_resize_px = draft.resize.binding.pixel_size();
    let selected_resize_text = resize_presets
        .iter()
        .find(|p| [p.width, p.height] == cur_resize_px)
        .map_or_else(
            || format!("Custom · {}×{}", cur_resize_px[0], cur_resize_px[1]),
            |p| format!("{} · {}", p.label, p.dimensions_text()),
        );
    quick_edit_row(ui, "Preset", |ui, ctrl_w| {
        let combo = egui::ComboBox::from_id_salt("qe-resize-preset")
            .width(ctrl_w)
            .truncate()
            .selected_text(&selected_resize_text)
            .show_ui(ui, |ui| {
                for preset in &resize_presets {
                    let item_text = format!("{} · {}", preset.label, preset.dimensions_text());
                    let selected = [preset.width, preset.height] == cur_resize_px;
                    if ui.selectable_label(selected, item_text).clicked() {
                        draft.resize.binding.set_pixels(preset.width, preset.height);
                    }
                }
            });
        semantics.record_response(
            "combo-qe-resize-preset",
            "combobox",
            "Resize Preset",
            &combo.response,
            false,
            Some(selected_resize_text),
        );
    });

    ui.add_space(2.0);
    quick_edit_row(ui, "Filter", |ui, ctrl_w| {
        let filters = [
            (ViewerResample::Nearest, "Nearest"),
            (ViewerResample::Bilinear, "Bilinear"),
            (ViewerResample::Bicubic, "Bicubic"),
            (ViewerResample::Lanczos, "Lanczos"),
        ];
        let options: Vec<SegmentOption> = filters
            .iter()
            .map(|(_, label)| SegmentOption {
                id: label.to_lowercase().leak(),
                label,
                icon: None,
                tooltip: "",
            })
            .collect();
        let selected = filters
            .iter()
            .position(|(r, _)| *r == draft.resize.resample)
            .unwrap_or(2);
        let out = segmented_control_sized(ui, &options, selected, ctrl_w, DesignTokens::CONTROL_HEIGHT);
        semantics.record_response(
            "seg-qe-resample",
            "segmented",
            "Resample filter",
            &out.response,
            false,
            Some(draft.resize.resample.label().to_owned()),
        );
        if let Some(idx) = out.clicked_index {
            draft.resize.resample = filters[idx].0;
        }
    });

    let resize_ops = draft.ops_for(EditTool::Resize, source);
    ui.horizontal(|ui| {
        let apply = button(
            ui,
            "Apply Resize",
            Some(Icon::Check),
            ButtonVariant::Primary,
            ready && !resize_ops.is_empty(),
        );
        semantics.record_response(
            "btn-qe-apply-resize",
            "button",
            "Apply Resize",
            &apply,
            false,
            Some(format!("ops={}", resize_ops.len())),
        );
        if apply.clicked() {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::ApplyEdits {
                    request: viewer_protocol::ViewerEditRequest {
                        ops: resize_ops.clone(),
                        include_view_transform: true,
                        include_color_adjust: true,
                        color: None,
                    },
                },
            ));
            if let Some(src) = source {
                draft.resize.binding.reset(src[0], src[1]);
            }
        }
        if button(
            ui,
            "Cancel",
            None,
            ButtonVariant::Secondary,
            binding_changed,
        )
        .clicked()
            && let Some(src) = source
        {
            draft.resize.binding.reset(src[0], src[1]);
        }
    });

    // ---------- Footer: history + preview state ----------
    let dirty_stack = ctx.edit.is_dirty();
    if dirty_stack || ctx.preview_rendering || ctx.preview_error.is_some() {
        tool_separator(ui);
    }
    if let Some(err) = &ctx.preview_error {
        ui.label(
            RichText::new(format!("Preview failed: {err}"))
                .small()
                .color(pal.text_muted),
        );
    } else if ctx.preview_rendering {
        ui.label(
            RichText::new("Rendering preview…")
                .small()
                .color(pal.text_muted),
        );
    } else if let Some([pw, ph]) = ctx.preview_size
        && dirty_stack
    {
        ui.label(
            RichText::new(format!("Canvas preview {pw} × {ph} px"))
                .small()
                .color(pal.text_muted),
        );
    }
    if dirty_stack {
        ui.label(
            RichText::new(format!("Applied ({} step(s))", ctx.edit.stack.len()))
                .small()
                .color(pal.text_secondary),
        );
        for (idx, op) in ctx.edit.stack.iter().enumerate() {
            ui.label(
                RichText::new(format!("{}. {}", idx + 1, op.label()))
                    .small()
                    .color(pal.text_muted),
            );
        }
        if button(ui, "Reset All", None, ButtonVariant::Secondary, true).clicked() {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::ResetEdits,
            ));
            draft.clear();
        }
    }
    if let Some(result) = ctx.edit.last_export.as_ref()
        && dirty_stack
    {
        ui.label(
            RichText::new(format!(
                "Last export: {} ({} × {})",
                result.path, result.width, result.height
            ))
            .small()
            .color(pal.text_muted),
        );
    }
}

fn tool_separator(ui: &mut Ui) {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(2.0);
}

/// Build a binder view over the normalized crop rect.
fn crop_binding(crop: &CropDraft, source: Option<[u32; 2]>) -> SizeBinding {
    let [w, h] = source.map(|s| crop.pixels(s)).unwrap_or([1, 1]);
    let mut binding = SizeBinding::new(w, h);
    binding.width_unit = SizeUnit::Px;
    binding.height_unit = SizeUnit::Px;
    binding
}

/// One normalized offset scrubber (`X` / `Y`), labelled in pixels of the source.
/// Two-column row matching `comp_egui_kit::size_binding` (`64 pt` label + `6 pt` gap + `ctrl_w`).
fn quick_edit_row(ui: &mut Ui, label: &str, add_control: impl FnOnce(&mut Ui, f32)) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(200.0);
    let label_w = 64.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(110.0);
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_sized(
            Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
            egui::Label::new(RichText::new(label).small().color(pal.text_secondary)),
        );
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                add_control(ui, ctrl_w);
            },
        );
    });
}

fn offset_scrubber(
    ui: &mut Ui,
    value: &mut f32,
    label: &str,
    id: &str,
    source: Option<[u32; 2]>,
    axis: usize,
) -> bool {
    let pal = active_palette(ui.ctx());
    let max_px = source.map(|s| s[axis].max(1)).unwrap_or(1);
    let mut px = (*value * max_px as f32).round();
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            Vec2::new(52.0, 22.0),
            egui::Label::new(RichText::new(label).small().color(pal.text_secondary)),
        );
        let drag = ui.add(
            egui::DragValue::new(&mut px)
                .speed(1.0)
                .range(0.0..=max_px as f32)
                .max_decimals(0),
        );
        if drag.changed() {
            *value = (px / max_px as f32).clamp(0.0, 1.0);
            changed = true;
        }
        ui.label(
            RichText::new(format!("{:.0}%", *value * 100.0))
                .small()
                .color(pal.text_muted),
        );
    });
    let _ = id;
    changed
}

/// Mirror the widget's plain nodes into the app's semantic tree, prefixed per tool.
fn publish_nodes(semantics: &mut SemanticCollector, nodes: Vec<SizeBindingNode>, prefix: &str) {
    for node in nodes {
        semantics.push(ViewportSemanticNode {
            id: format!("{prefix}-{}", node.id),
            role: node.role.to_owned(),
            label: node.label,
            rect: Some(node.rect),
            enabled: node.enabled,
            selected: node.selected,
            visible: true,
            value: Some(node.value),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft_with_crop() -> QuickEditDraft {
        let mut d = QuickEditDraft::default();
        d.crop.enabled = true;
        d.crop.x = 0.25;
        d.crop.y = 0.10;
        d.crop.width = 0.5;
        d.crop.height = 0.4;
        d.seeded_size = Some([400, 200]);
        d
    }

    #[test]
    fn tools_project_independently() {
        let mut d = draft_with_crop();
        d.resize.binding.set_pixels(100, 50);
        d.resize.resample = ViewerResample::Nearest;

        let crop = d.ops_for(EditTool::Crop, Some([400, 200]));
        assert_eq!(crop.len(), 1);
        assert!(matches!(crop[0], ViewerEditOp::Crop { .. }));

        let resize = d.ops_for(EditTool::Resize, Some([400, 200]));
        assert_eq!(resize.len(), 1);
        assert!(matches!(
            resize[0],
            ViewerEditOp::Resize {
                width: 100,
                height: 50,
                ..
            }
        ));

        // Transform never stages anything.
        assert!(d.ops_for(EditTool::Transform, Some([400, 200])).is_empty());
    }

    #[test]
    fn clearing_one_tool_leaves_the_other_staged() {
        let mut d = draft_with_crop();
        d.resize.binding.set_pixels(100, 50);
        d.crop = CropDraft::default();
        assert!(d.ops_for(EditTool::Crop, Some([400, 200])).is_empty());
        assert_eq!(d.ops_for(EditTool::Resize, Some([400, 200])).len(), 1);
    }

    #[test]
    fn crop_pixels_round_trip_through_the_binder() {
        let mut crop = CropDraft {
            enabled: true,
            ..Default::default()
        };
        crop.set_pixels(200, 100, [400, 200]);
        assert_eq!(crop.pixels([400, 200]), [200, 100]);
        assert_eq!(crop.x, 0.0);
        assert!(crop.is_modified());
    }

    #[test]
    fn offsets_clamp_so_the_rect_stays_inside() {
        let mut crop = CropDraft {
            enabled: true,
            x: 0.9,
            y: 0.9,
            width: 0.5,
            height: 0.5,
        };
        crop.clamp();
        assert_eq!(crop.x, 0.5);
        assert_eq!(crop.y, 0.5);
    }

    #[test]
    fn resize_at_source_size_is_not_a_modification() {
        let mut d = QuickEditDraft::default();
        d.seed_source(Some([640, 480]));
        assert!(d.ops_for(EditTool::Resize, Some([640, 480])).is_empty());
        d.resize.binding.set_pixels(320, 240);
        assert_eq!(d.ops_for(EditTool::Resize, Some([640, 480])).len(), 1);
    }

    #[test]
    fn seeding_a_new_image_resets_the_binder_but_not_an_active_crop() {
        let mut d = draft_with_crop();
        d.seed_source(Some([800, 600]));
        assert!(d.crop.enabled, "active crop survives a re-seed");
        assert_eq!(d.seeded_size, Some([800, 600]));
        d.crop.enabled = false;
        d.seed_source(Some([1024, 768]));
        assert_eq!(d.crop, CropDraft::default());
    }
}
