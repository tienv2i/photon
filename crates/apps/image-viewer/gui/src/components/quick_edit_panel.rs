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
    PAPER_PRESETS, RATIO_PRESETS, STANDARD_SIZE_PRESETS, fit_ratio_to_grid, lora_presets_for,
};
use comp_egui_kit::{
    ButtonVariant, ColorPresetOption, DesignTokens, Icon, SegmentOption, SizeBinding,
    active_palette, button, color_picker_dialog, icon_button, preset_color_dropdown,
    section_heading, segmented_control_sized, width_height_ratio,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Align, RichText, Ui, Vec2};
use viewer_protocol::{ViewerEditOp, ViewerEditState, ViewerResample};

use super::ViewerUiIntent;

/// Which staged tool section a `ViewerUiIntent` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTool {
    Crop,
    Resize,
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
    /// Persistent Width / Height / Ratio binder (retains units, locks, and in-progress edits).
    pub binding: SizeBinding,
}

impl Default for CropDraft {
    fn default() -> Self {
        Self {
            enabled: false,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            binding: SizeBinding::new(1, 1),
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

    /// Re-seed `binding` from the current crop rect in source pixels without losing units/locks.
    pub fn sync_binding(&mut self, source: Option<[u32; 2]>) {
        let [w, h] = source.map(|s| self.pixels(s)).unwrap_or([1, 1]);
        self.binding.reset(w, h);
    }

    /// Reset crop rect to full image while preserving binder locks/units.
    fn reset_rect(&mut self, enabled: bool, source: Option<[u32; 2]>) {
        self.enabled = enabled;
        self.x = 0.0;
        self.y = 0.0;
        self.width = 1.0;
        self.height = 1.0;
        self.sync_binding(source);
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

/// Pad color preset choice for Viewer Quick Edit Resize (`Pad Fill` mode).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResizePadColor {
    Transparent,
    White,
    #[default]
    Black,
    Custom,
}

/// Staged resize values.
#[derive(Debug, Clone, PartialEq)]
pub struct ResizeDraft {
    pub binding: SizeBinding,
    pub resample: ViewerResample,
    /// Which LoRA bucket table the preset strip is showing (`768` or `1024`).
    pub tier: u32,
    /// When `true`, preserve aspect ratio inside target W×H and fill margins with `pad_color`.
    pub pad_fill: bool,
    pub pad_color: ResizePadColor,
    pub pad_custom_rgb: [u8; 3],
    pub pad_picker_open: bool,
}

impl Default for ResizeDraft {
    fn default() -> Self {
        Self {
            binding: SizeBinding::new(1, 1),
            resample: ViewerResample::Bicubic,
            tier: 1024,
            pad_fill: false,
            pad_color: ResizePadColor::Black,
            pad_custom_rgb: [37, 99, 235],
            pad_picker_open: false,
        }
    }
}

impl ResizeDraft {
    pub fn effective_pad_rgba(&self) -> [u8; 4] {
        match self.pad_color {
            ResizePadColor::Transparent => [0, 0, 0, 0],
            ResizePadColor::White => [255, 255, 255, 255],
            ResizePadColor::Black => [0, 0, 0, 255],
            ResizePadColor::Custom => [
                self.pad_custom_rgb[0],
                self.pad_custom_rgb[1],
                self.pad_custom_rgb[2],
                255,
            ],
        }
    }

    fn op(&self, source: [u32; 2]) -> Option<ViewerEditOp> {
        let [w, h] = self.binding.pixel_size();
        ([w, h] != source).then_some(ViewerEditOp::Resize {
            width: w,
            height: h,
            resample: self.resample,
            pad_rgba: self.pad_fill.then(|| self.effective_pad_rgba()),
        })
    }
}

/// Active tool tab below Transform (`Crop` vs `Resize` — mutually exclusive, symmetric).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickEditTab {
    #[default]
    Crop,
    Resize,
}

/// Panel-local staged state. Never persisted; `Apply` converts each tool to [`ViewerEditOp`]s.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuickEditDraft {
    pub active_tab: QuickEditTab,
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
        self.crop = CropDraft {
            enabled: self.active_tab == QuickEditTab::Crop,
            ..CropDraft::default()
        };
        self.resize = ResizeDraft::default();
        self.seeded_size = None;
    }

    pub fn is_modified(&self) -> bool {
        self.crop.is_modified() || self.resize_seeded_modified()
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
            self.crop.reset_rect(false, Some(source));
        } else {
            self.crop.sync_binding(Some(source));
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
    /// `true` when the active file is a writable raster format on disk (can backup + overwrite).
    pub can_save_in_place: bool,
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
    ui.horizontal_wrapped(|ui| {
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

    // ---------- Tool Tabs: Crop | Resize (Option A, symmetric & mutually exclusive) ----------
    tool_separator(ui);
    let source = ctx.source_size;
    let tab_w = ui.available_width().max(170.0);
    let tabs = [
        SegmentOption {
            id: "qe-tab-crop",
            label: "Crop",
            icon: None,
            tooltip: "Crop region and aspect ratio",
        },
        SegmentOption {
            id: "qe-tab-resize",
            label: "Resize",
            icon: None,
            tooltip: "Resize dimensions and LoRA bucket presets",
        },
    ];
    let selected_tab = match draft.active_tab {
        QuickEditTab::Crop => 0,
        QuickEditTab::Resize => 1,
    };
    let tab_out =
        segmented_control_sized(ui, &tabs, selected_tab, tab_w, DesignTokens::CONTROL_HEIGHT);
    semantics.record_response(
        "seg-qe-tool-tab",
        "segmented",
        "Quick Edit Tool",
        &tab_out.response,
        false,
        Some(match draft.active_tab {
            QuickEditTab::Crop => "Crop".to_owned(),
            QuickEditTab::Resize => "Resize".to_owned(),
        }),
    );
    if let Some(idx) = tab_out.clicked_index {
        let next = if idx == 0 {
            QuickEditTab::Crop
        } else {
            QuickEditTab::Resize
        };
        if next != draft.active_tab {
            draft.active_tab = next;
            if next == QuickEditTab::Crop {
                draft.crop.reset_rect(true, source);
            } else {
                draft.crop.enabled = false;
            }
        }
    } else {
        draft.crop.enabled = draft.active_tab == QuickEditTab::Crop;
    }
    ui.add_space(4.0);

    if draft.active_tab == QuickEditTab::Crop {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Crop Box").small().color(pal.text_secondary));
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

        crop_xy_row(ui, &mut draft.crop, source, semantics);

        let mut nodes: Vec<SizeBindingNode> = Vec::new();
        if ui
            .push_id("qe-crop-size", |ui| {
                width_height_ratio(ui, &mut draft.crop.binding, &mut nodes)
            })
            .inner
            && let Some(src) = source
        {
            let [w, h] = draft.crop.binding.pixel_size();
            draft.crop.set_pixels(w, h, src);
        }
        publish_nodes(semantics, nodes, "qe-crop");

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
                        draft.crop.reset_rect(true, source);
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
                            draft.crop.sync_binding(Some(src));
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

        let crop_ops = draft.ops_for(EditTool::Crop, source);
        ui.add_space(4.0);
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
                draft.crop.reset_rect(true, source);
            }
            let clear = button(
                ui,
                "Reset Crop",
                None,
                ButtonVariant::Secondary,
                draft.crop.is_modified(),
            );
            semantics.record_response(
                "btn-qe-cancel-crop",
                "button",
                "Reset Crop",
                &clear,
                false,
                None,
            );
            if clear.clicked() {
                draft.crop.reset_rect(true, source);
            }
        });
    } else {
        // The binder edits `draft.resize.binding` directly, so a half-typed value survives the frame.
        let mut nodes: Vec<SizeBindingNode> = Vec::new();
        let binding_changed = ui
            .push_id("qe-resize-size", |ui| {
                width_height_ratio(ui, &mut draft.resize.binding, &mut nodes)
            })
            .inner;
        publish_nodes(semantics, nodes, "qe-resize");

        // All aspect presets (1024 & 768 tiers) merged into one Preset dropdown.
        ui.add_space(2.0);
        let mut resize_presets = lora_presets_for(1024, source);
        for p in lora_presets_for(768, source) {
            if !resize_presets
                .iter()
                .any(|q| q.width == p.width && q.height == p.height)
            {
                resize_presets.push(p);
            }
        }
        let cur_resize_px = draft.resize.binding.pixel_size();
        let selected_resize_text = PAPER_PRESETS
            .iter()
            .chain(STANDARD_SIZE_PRESETS.iter())
            .chain(resize_presets.iter())
            .find(|p| [p.width, p.height] == cur_resize_px)
            .map_or_else(
                || format!("Custom · {}×{}", cur_resize_px[0], cur_resize_px[1]),
                |p| format!("{} · {}", p.label, p.dimensions_text()),
            );
        quick_edit_row(ui, "Preset", |ui, ctrl_w| {
            let pal = active_palette(ui.ctx());
            let combo = egui::ComboBox::from_id_salt("qe-resize-preset")
                .width(ctrl_w)
                .truncate()
                .selected_text(&selected_resize_text)
                .show_ui(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Paper (300 DPI)")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                    for preset in &PAPER_PRESETS {
                        let item_text = format!("{} · {}", preset.label, preset.dimensions_text());
                        let selected = [preset.width, preset.height] == cur_resize_px;
                        if ui.selectable_label(selected, item_text).clicked() {
                            draft.resize.binding.set_pixels(preset.width, preset.height);
                        }
                    }
                    ui.separator();
                    ui.label(
                        egui::RichText::new("Standard")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                    for preset in &STANDARD_SIZE_PRESETS {
                        let item_text = format!("{} · {}", preset.label, preset.dimensions_text());
                        let selected = [preset.width, preset.height] == cur_resize_px;
                        if ui.selectable_label(selected, item_text).clicked() {
                            draft.resize.binding.set_pixels(preset.width, preset.height);
                        }
                    }
                    ui.separator();
                    ui.label(
                        egui::RichText::new("AI / LoRA")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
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
            let cur_label = draft.resize.resample.label();
            let combo = egui::ComboBox::from_id_salt("qe-resize-filter")
                .width(ctrl_w)
                .truncate()
                .selected_text(cur_label)
                .show_ui(ui, |ui| {
                    for (mode, label) in filters {
                        if ui
                            .selectable_label(draft.resize.resample == mode, label)
                            .clicked()
                        {
                            draft.resize.resample = mode;
                        }
                    }
                });
            semantics.record_response(
                "combo-qe-resample",
                "combobox",
                "Resample filter",
                &combo.response,
                false,
                Some(cur_label.to_owned()),
            );
        });

        ui.add_space(2.0);
        quick_edit_row(ui, "Mode", |ui, ctrl_w| {
            let mode_opts = [
                SegmentOption {
                    id: "exact",
                    label: "Exact",
                    icon: None,
                    tooltip: "Resize directly to target W×H",
                },
                SegmentOption {
                    id: "pad_fill",
                    label: "Pad Fill",
                    icon: None,
                    tooltip: "Keep aspect ratio inside W×H and fill margins with color",
                },
            ];
            let cur = usize::from(draft.resize.pad_fill);
            let out =
                segmented_control_sized(ui, &mode_opts, cur, ctrl_w, DesignTokens::CONTROL_HEIGHT);
            if let Some(sel) = out.clicked_index {
                draft.resize.pad_fill = sel == 1;
            }
            semantics.record_response(
                "seg-qe-resize-mode",
                "radiogroup",
                "Resize Mode",
                &out.response,
                false,
                Some(if draft.resize.pad_fill {
                    "pad_fill".to_owned()
                } else {
                    "exact".to_owned()
                }),
            );
        });

        if draft.resize.pad_fill {
            ui.add_space(2.0);
            let presets = [
                ColorPresetOption {
                    label: "Transparent",
                    swatch_rgb: None,
                    is_checkerboard: true,
                    is_custom: false,
                },
                ColorPresetOption {
                    label: "White",
                    swatch_rgb: Some([255, 255, 255]),
                    is_checkerboard: false,
                    is_custom: false,
                },
                ColorPresetOption {
                    label: "Black",
                    swatch_rgb: Some([0, 0, 0]),
                    is_checkerboard: false,
                    is_custom: false,
                },
                ColorPresetOption {
                    label: "Custom…",
                    swatch_rgb: Some(draft.resize.pad_custom_rgb),
                    is_checkerboard: false,
                    is_custom: true,
                },
            ];
            let sel_idx = match draft.resize.pad_color {
                ResizePadColor::Transparent => 0,
                ResizePadColor::White => 1,
                ResizePadColor::Black => 2,
                ResizePadColor::Custom => 3,
            };
            quick_edit_row(ui, "Pad Color", |ui, ctrl_w| {
                let dd = preset_color_dropdown(
                    ui,
                    "qe_resize_pad_color",
                    &presets,
                    sel_idx,
                    draft.resize.pad_custom_rgb,
                    ctrl_w,
                );
                if dd.open_custom_picker {
                    draft.resize.pad_picker_open = true;
                }
                if let Some(new_idx) = dd.selected_index {
                    draft.resize.pad_color = match new_idx {
                        0 => ResizePadColor::Transparent,
                        1 => ResizePadColor::White,
                        2 => ResizePadColor::Black,
                        _ => ResizePadColor::Custom,
                    };
                }
            });
        }

        if draft.resize.pad_picker_open {
            let picker = color_picker_dialog(
                ui.ctx(),
                "qe_resize_pad_color_picker",
                &mut draft.resize.pad_picker_open,
                &mut draft.resize.pad_custom_rgb,
            );
            if picker.applied {
                draft.resize.pad_color = ResizePadColor::Custom;
            }
        }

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

        // ---------- Footer: Save / Reset buttons first, then History below ----------
    }
    let dirty_stack = ctx.edit.is_dirty();
    tool_separator(ui);
    ui.horizontal(|ui| {
        let save_btn = button(
            ui,
            "Save Changes",
            Some(Icon::Check),
            ButtonVariant::Primary,
            ready && dirty_stack && ctx.can_save_in_place,
        )
        .on_hover_text(if ctx.can_save_in_place {
            "Backup original (.bak), overwrite file, and reload"
        } else {
            "In-place save is only supported for PNG/JPEG/WebP/TIFF/BMP/TGA/QOI files"
        });
        semantics.record_response(
            "btn-qe-save-in-place",
            "button",
            "Save Changes",
            &save_btn,
            false,
            None,
        );
        if save_btn.clicked() {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::SaveEditedInPlace,
            ));
        }

        let reset_btn = button(
            ui,
            "Reset",
            None,
            ButtonVariant::Secondary,
            ready && dirty_stack,
        );
        semantics.record_response(
            "btn-qe-reset-all",
            "button",
            "Reset Edits",
            &reset_btn,
            false,
            None,
        );
        if reset_btn.clicked() {
            intents.push(ViewerUiIntent::Domain(
                viewer_protocol::ViewerCommand::ResetEdits,
            ));
            draft.clear();
        }
    });

    if let Some(err) = &ctx.preview_error {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Preview failed: {err}"))
                .small()
                .color(pal.text_muted),
        );
    } else if ctx.preview_rendering {
        ui.add_space(4.0);
        ui.label(
            RichText::new("Rendering preview…")
                .small()
                .color(pal.text_muted),
        );
    } else if let Some([pw, ph]) = ctx.preview_size
        && dirty_stack
    {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Preview {pw} × {ph} px (unsaved)"))
                .small()
                .color(pal.text_muted),
        );
    }
    if dirty_stack {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("History ({} step(s))", ctx.edit.stack.len()))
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

/// One normalized offset scrubber (`X` / `Y`), labelled in pixels of the source.
/// Two-column row matching `comp_egui_kit::size_binding` (`52 pt` label + `6 pt` gap + `ctrl_w`).
fn quick_edit_row(ui: &mut Ui, label: &str, add_control: impl FnOnce(&mut Ui, f32)) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(170.0);
    let label_w = 52.0_f32;
    let gap = 6.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(100.0);
    ui.horizontal(|ui| {
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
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

/// Coordinate `(X, Y)` row in source pixels, clamped so `x + width <= source_w` and
/// `y + height <= source_h`.
fn crop_xy_row(
    ui: &mut Ui,
    crop: &mut CropDraft,
    source: Option<[u32; 2]>,
    semantics: &mut SemanticCollector,
) -> bool {
    let pal = active_palette(ui.ctx());
    let [sw, sh] = source.map(|s| [s[0].max(1), s[1].max(1)]).unwrap_or([1, 1]);
    let [cw, ch] = crop.pixels([sw, sh]);
    let max_x = sw.saturating_sub(cw) as f32;
    let max_y = sh.saturating_sub(ch) as f32;
    let mut x_px = (crop.x * sw as f32).round().clamp(0.0, max_x);
    let mut y_px = (crop.y * sh as f32).round().clamp(0.0, max_y);
    let mut changed = false;

    quick_edit_row(ui, "X / Y", |ui, ctrl_w| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let field_w = ((ctrl_w - 36.0) * 0.5).clamp(40.0, 74.0);
        let rx = ui
            .add_enabled_ui(max_x > 0.0, |ui| {
                ui.add_sized(
                    Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut x_px)
                        .speed(1.0)
                        .range(0.0..=max_x)
                        .max_decimals(0),
                )
            })
            .inner;
        if rx.changed() {
            crop.x = (x_px / sw as f32).clamp(0.0, (1.0 - crop.width).max(0.0));
            changed = true;
        }
        ui.label(RichText::new("/").small().color(pal.text_muted));
        let ry = ui
            .add_enabled_ui(max_y > 0.0, |ui| {
                ui.add_sized(
                    Vec2::new(field_w, DesignTokens::CONTROL_HEIGHT),
                    egui::DragValue::new(&mut y_px)
                        .speed(1.0)
                        .range(0.0..=max_y)
                        .max_decimals(0),
                )
            })
            .inner;
        if ry.changed() {
            crop.y = (y_px / sh as f32).clamp(0.0, (1.0 - crop.height).max(0.0));
            changed = true;
        }
        ui.label(RichText::new("px").small().color(pal.text_muted));

        semantics.record_response(
            "num-qe-crop-x",
            "spinbutton",
            "Crop X",
            &rx,
            false,
            Some(format!("{:.0}", x_px)),
        );
        semantics.record_response(
            "num-qe-crop-y",
            "spinbutton",
            "Crop Y",
            &ry,
            false,
            Some(format!("{:.0}", y_px)),
        );
    });
    changed
}

/// Interactive drag mode for the on-canvas crop frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropDragMode {
    Move,
    ResizeLeft,
    ResizeRight,
    ResizeTop,
    ResizeBottom,
    ResizeTopLeft,
    ResizeTopRight,
    ResizeBottomLeft,
    ResizeBottomRight,
    DrawNew,
}

impl CropDragMode {
    pub fn cursor_icon(self, dragging: bool) -> egui::CursorIcon {
        match self {
            Self::Move => {
                if dragging {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                }
            }
            Self::ResizeLeft | Self::ResizeRight => egui::CursorIcon::ResizeHorizontal,
            Self::ResizeTop | Self::ResizeBottom => egui::CursorIcon::ResizeVertical,
            Self::ResizeTopLeft | Self::ResizeBottomRight => egui::CursorIcon::ResizeNwSe,
            Self::ResizeTopRight | Self::ResizeBottomLeft => egui::CursorIcon::ResizeNeSw,
            Self::DrawNew => egui::CursorIcon::Crosshair,
        }
    }
}

/// Hit-test a pointer position against the crop frame's corners, edges, and interior.
pub fn hit_test_crop_handle(
    crop_rect: egui::Rect,
    pos: egui::Pos2,
    can_move_interior: bool,
) -> CropDragMode {
    let tol = 10.0_f32;
    let expanded = crop_rect.expand(tol);
    if !expanded.contains(pos) {
        return CropDragMode::DrawNew;
    }
    let near_l = (pos.x - crop_rect.left()).abs() <= tol;
    let near_r = (pos.x - crop_rect.right()).abs() <= tol;
    let near_t = (pos.y - crop_rect.top()).abs() <= tol;
    let near_b = (pos.y - crop_rect.bottom()).abs() <= tol;

    match (near_l, near_r, near_t, near_b) {
        (true, false, true, false) => CropDragMode::ResizeTopLeft,
        (false, true, true, false) => CropDragMode::ResizeTopRight,
        (true, false, false, true) => CropDragMode::ResizeBottomLeft,
        (false, true, false, true) => CropDragMode::ResizeBottomRight,
        (true, false, _, _) => CropDragMode::ResizeLeft,
        (false, true, _, _) => CropDragMode::ResizeRight,
        (_, _, true, false) => CropDragMode::ResizeTop,
        (_, _, false, true) => CropDragMode::ResizeBottom,
        _ if can_move_interior && crop_rect.contains(pos) => CropDragMode::Move,
        _ => CropDragMode::DrawNew,
    }
}

/// Compute the updated canvas crop rectangle for a drag gesture, clamped to `image_rect`.
pub fn apply_crop_canvas_drag(
    mode: CropDragMode,
    start_rect: egui::Rect,
    image_rect: egui::Rect,
    origin: egui::Pos2,
    current: egui::Pos2,
) -> Option<egui::Rect> {
    let min_edge = 12.0_f32.min(image_rect.width()).min(image_rect.height());
    let dx = current.x - origin.x;
    let dy = current.y - origin.y;

    let mut l = start_rect.left();
    let mut r = start_rect.right();
    let mut t = start_rect.top();
    let mut b = start_rect.bottom();

    match mode {
        CropDragMode::DrawNew => {
            if (current - origin).length() < 4.0 {
                return None;
            }
            let drawn = egui::Rect::from_two_pos(origin, current).intersect(image_rect);
            if drawn.width() < 4.0 || drawn.height() < 4.0 {
                return None;
            }
            return Some(drawn);
        }
        CropDragMode::Move => {
            let clamped_dx = dx.clamp(image_rect.left() - l, image_rect.right() - r);
            let clamped_dy = dy.clamp(image_rect.top() - t, image_rect.bottom() - b);
            l += clamped_dx;
            r += clamped_dx;
            t += clamped_dy;
            b += clamped_dy;
        }
        CropDragMode::ResizeLeft => {
            l = (l + dx).clamp(image_rect.left(), r - min_edge);
        }
        CropDragMode::ResizeRight => {
            r = (r + dx).clamp(l + min_edge, image_rect.right());
        }
        CropDragMode::ResizeTop => {
            t = (t + dy).clamp(image_rect.top(), b - min_edge);
        }
        CropDragMode::ResizeBottom => {
            b = (b + dy).clamp(t + min_edge, image_rect.bottom());
        }
        CropDragMode::ResizeTopLeft => {
            l = (l + dx).clamp(image_rect.left(), r - min_edge);
            t = (t + dy).clamp(image_rect.top(), b - min_edge);
        }
        CropDragMode::ResizeTopRight => {
            r = (r + dx).clamp(l + min_edge, image_rect.right());
            t = (t + dy).clamp(image_rect.top(), b - min_edge);
        }
        CropDragMode::ResizeBottomLeft => {
            l = (l + dx).clamp(image_rect.left(), r - min_edge);
            b = (b + dy).clamp(t + min_edge, image_rect.bottom());
        }
        CropDragMode::ResizeBottomRight => {
            r = (r + dx).clamp(l + min_edge, image_rect.right());
            b = (b + dy).clamp(t + min_edge, image_rect.bottom());
        }
    }

    Some(egui::Rect::from_min_max(
        egui::Pos2::new(l, t),
        egui::Pos2::new(r, b),
    ))
}

/// Paint the interactive-style visual crop frame overlay (dimmed exterior + border + thirds grid +
/// corner handles) over the active single-page image rect.
pub fn paint_crop_overlay(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    crop_rect: egui::Rect,
    source_size: Option<[u32; 2]>,
    crop: &CropDraft,
    accent: egui::Color32,
) {
    let clipped_crop = crop_rect.intersect(image_rect);
    if !clipped_crop.is_positive() {
        return;
    }
    let p = painter.with_clip_rect(image_rect);
    let scrim = egui::Color32::from_black_alpha(125);
    // Top, bottom, left, right scrims around the active crop box.
    if clipped_crop.top() > image_rect.top() {
        p.rect_filled(
            egui::Rect::from_min_max(
                image_rect.left_top(),
                egui::Pos2::new(image_rect.right(), clipped_crop.top()),
            ),
            0.0,
            scrim,
        );
    }
    if clipped_crop.bottom() < image_rect.bottom() {
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::Pos2::new(image_rect.left(), clipped_crop.bottom()),
                image_rect.right_bottom(),
            ),
            0.0,
            scrim,
        );
    }
    if clipped_crop.left() > image_rect.left() {
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::Pos2::new(image_rect.left(), clipped_crop.top()),
                egui::Pos2::new(clipped_crop.left(), clipped_crop.bottom()),
            ),
            0.0,
            scrim,
        );
    }
    if clipped_crop.right() < image_rect.right() {
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::Pos2::new(clipped_crop.right(), clipped_crop.top()),
                egui::Pos2::new(image_rect.right(), clipped_crop.bottom()),
            ),
            0.0,
            scrim,
        );
    }

    // Rule-of-thirds guides.
    if clipped_crop.width() > 36.0 && clipped_crop.height() > 36.0 {
        let guide_stroke = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(64));
        for k in [1.0_f32 / 3.0, 2.0_f32 / 3.0] {
            let gx = clipped_crop.left() + clipped_crop.width() * k;
            let gy = clipped_crop.top() + clipped_crop.height() * k;
            p.line_segment(
                [
                    egui::Pos2::new(gx, clipped_crop.top()),
                    egui::Pos2::new(gx, clipped_crop.bottom()),
                ],
                guide_stroke,
            );
            p.line_segment(
                [
                    egui::Pos2::new(clipped_crop.left(), gy),
                    egui::Pos2::new(clipped_crop.right(), gy),
                ],
                guide_stroke,
            );
        }
    }

    // Outer frame + subtle dark halo for contrast on bright images.
    p.rect_stroke(
        clipped_crop,
        0.0,
        egui::Stroke::new(2.5, egui::Color32::from_black_alpha(120)),
        egui::StrokeKind::Inside,
    );
    p.rect_stroke(
        clipped_crop,
        0.0,
        egui::Stroke::new(1.5, accent),
        egui::StrokeKind::Inside,
    );

    // Corner handles.
    let corner_len = (clipped_crop.width().min(clipped_crop.height()) * 0.18).clamp(6.0, 14.0);
    let corner_stroke = egui::Stroke::new(2.5, egui::Color32::WHITE);
    let l = clipped_crop.left();
    let r = clipped_crop.right();
    let t = clipped_crop.top();
    let b = clipped_crop.bottom();
    for (pt, dx, dy) in [
        (egui::Pos2::new(l, t), 1.0_f32, 1.0_f32),
        (egui::Pos2::new(r, t), -1.0_f32, 1.0_f32),
        (egui::Pos2::new(l, b), 1.0_f32, -1.0_f32),
        (egui::Pos2::new(r, b), -1.0_f32, -1.0_f32),
    ] {
        p.line_segment(
            [pt, egui::Pos2::new(pt.x + dx * corner_len, pt.y)],
            corner_stroke,
        );
        p.line_segment(
            [pt, egui::Pos2::new(pt.x, pt.y + dy * corner_len)],
            corner_stroke,
        );
    }

    if let Some(src) = source_size {
        let [w, h] = crop.pixels(src);
        let label = format!("{w} × {h}");
        let pos = egui::Pos2::new(clipped_crop.left() + 6.0, clipped_crop.top() + 6.0);
        if clipped_crop.width() > 72.0 && clipped_crop.height() > 28.0 {
            let galley = p.layout_no_wrap(
                label,
                egui::FontId::proportional(11.0),
                egui::Color32::WHITE,
            );
            let badge_rect = egui::Rect::from_min_size(pos, galley.size() + egui::vec2(8.0, 4.0));
            p.rect_filled(badge_rect, 3.0, egui::Color32::from_black_alpha(165));
            p.galley(pos + egui::vec2(4.0, 2.0), galley, egui::Color32::WHITE);
        }
    }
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
            ..Default::default()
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
        assert!(!d.crop.enabled);
        assert!(!d.crop.is_modified());
        assert_eq!(d.crop.binding.pixel_size(), [1024, 768]);
    }

    #[test]
    fn quick_edit_panel_never_overflows_horizontally_in_sidebar_scroll_area() {
        let ctx = egui::Context::default();
        comp_egui_kit::fonts::install_builtin_noto(&ctx);
        for tab in [QuickEditTab::Crop, QuickEditTab::Resize] {
            let mut draft = QuickEditDraft {
                active_tab: tab,
                ..Default::default()
            };
            draft.seed_source(Some([1920, 1080]));
            draft.crop.enabled = tab == QuickEditTab::Crop;
            let edit_state = ViewerEditState::default();
            let panel_ctx = QuickEditPanelCtx {
                edit: &edit_state,
                source_size: Some([1920, 1080]),
                preview_rendering: false,
                preview_size: None,
                preview_error: None,
                single_image_mode: true,
                can_save_in_place: true,
            };
            let mut sem = SemanticCollector::new();
            let mut intents = Vec::new();
            let mut content_w = 0.0_f32;
            let mut inner_w = 0.0_f32;
            for _ in 0..3 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(268.0, 420.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let scroll_out = egui::ScrollArea::both()
                            .id_salt(("qe_overflow_test", tab as u8))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                egui::Frame::NONE
                                    .inner_margin(egui::Margin::symmetric(8, 8))
                                    .show(ui, |ui| {
                                        render_quick_edit_panel(
                                            ui,
                                            &mut draft,
                                            &panel_ctx,
                                            &mut intents,
                                            &mut sem,
                                        );
                                    });
                            });
                        content_w = scroll_out.content_size.x;
                        inner_w = scroll_out.inner_rect.width();
                    },
                );
                out.textures_delta.clear();
            }
            assert!(
                content_w <= inner_w + 1.0,
                "Quick Edit ({tab:?}) overflowed horizontally: content_w={content_w}, inner_w={inner_w}"
            );
        }
    }

    #[test]
    fn crop_handle_hit_test_and_move_resize_clamp_inside_image() {
        let img = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(400.0, 300.0));
        let crop =
            egui::Rect::from_min_max(egui::Pos2::new(100.0, 80.0), egui::Pos2::new(260.0, 200.0));
        assert_eq!(
            hit_test_crop_handle(crop, egui::Pos2::new(102.0, 82.0), true),
            CropDragMode::ResizeTopLeft
        );
        assert_eq!(
            hit_test_crop_handle(crop, egui::Pos2::new(260.0, 140.0), true),
            CropDragMode::ResizeRight
        );
        assert_eq!(
            hit_test_crop_handle(crop, egui::Pos2::new(180.0, 140.0), true),
            CropDragMode::Move
        );
        assert_eq!(
            hit_test_crop_handle(crop, egui::Pos2::new(180.0, 140.0), false),
            CropDragMode::DrawNew
        );
        assert_eq!(
            hit_test_crop_handle(crop, egui::Pos2::new(20.0, 20.0), true),
            CropDragMode::DrawNew
        );

        // Move clamps at image edges without changing dimensions.
        let moved = apply_crop_canvas_drag(
            CropDragMode::Move,
            crop,
            img,
            egui::Pos2::new(180.0, 140.0),
            egui::Pos2::new(500.0, 500.0),
        )
        .unwrap();
        assert_eq!(moved.width(), crop.width());
        assert_eq!(moved.height(), crop.height());
        assert_eq!(moved.right(), img.right());
        assert_eq!(moved.bottom(), img.bottom());

        // Resize bottom-right clamps to image bounds and respects min size.
        let resized = apply_crop_canvas_drag(
            CropDragMode::ResizeBottomRight,
            crop,
            img,
            egui::Pos2::new(260.0, 200.0),
            egui::Pos2::new(0.0, 0.0),
        )
        .unwrap();
        assert_eq!(resized.left(), crop.left());
        assert_eq!(resized.top(), crop.top());
        assert!(resized.width() >= 12.0 && resized.height() >= 12.0);
    }
}
