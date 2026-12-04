//! Four separated, focused Batch Operation dialogs for `photon-image-manager`:
//! 1. **Batch Rotate** (`90° CW` / `180°` / `90° CCW`)
//! 2. **Batch Flip** (`Horizontal` / `Vertical` / `Both`)
//! 3. **Batch Resize** (`Fit` / `Fill & Pad` with color picker / `Stretch`)
//! 4. **Batch Crop** (`X / Y` coordinates or 9-point `Anchor` grid, in `px` or `%`)
//!
//! Strictly adheres to `AGENTS.md §4` (`comp-egui-kit` laws): fixed `id_salt` and stable height,
//! `DialogFooterSpec` with `.with_enabled(can_confirm)`, `preset_color_dropdown` + `color_picker_dialog`
//! (`Order::Tooltip`), and zero early-return inside dialog bodies.

use std::path::Path;

use comp_egui_kit::size_presets::{LORA_768, LORA_1024, PAPER_PRESETS, STANDARD_SIZE_PRESETS};
use comp_egui_kit::{
    ButtonVariant, ColorPresetOption, DesignTokens, DialogAction, DialogFooterButton,
    DialogFooterSpec, Icon, ModalDialogOptions, SegmentOption, active_palette, button,
    color_picker_dialog, modal_dialog_with_footer_opts, preset_color_dropdown,
    segmented_control_sized, setting_dimensions_row, setting_row,
};
use comp_image::{detect_writable_raster_format, is_animated_webp_file};
use egui::{ComboBox, Context, RichText, TextEdit, Ui, Vec2};
use manager_protocol::{
    BatchActionKind, BatchCropAnchor, BatchCropCoordMode, BatchCropUnit, BatchFlipAxis,
    BatchOutputMode, BatchOutputOptions, BatchResample, BatchResizeMode, BatchRotateAngle,
    ManagerCommand,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EligibilityStats {
    pub total: usize,
    pub eligible: usize,
    pub skipped_dirs: usize,
    pub skipped_unsupported: usize,
}

impl EligibilityStats {
    pub fn from_paths(paths: &[String]) -> Self {
        let mut eligible = 0usize;
        let mut skipped_dirs = 0usize;
        let mut skipped_unsupported = 0usize;
        for raw in paths {
            let p = Path::new(raw);
            if p.is_dir() {
                skipped_dirs += 1;
            } else if let Some(fmt) = detect_writable_raster_format(p) {
                if fmt == comp_image::WritableRasterFormat::Webp && is_animated_webp_file(p) {
                    skipped_unsupported += 1;
                } else {
                    eligible += 1;
                }
            } else {
                skipped_unsupported += 1;
            }
        }
        Self {
            total: paths.len(),
            eligible,
            skipped_dirs,
            skipped_unsupported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadColorChoice {
    Transparent,
    White,
    Black,
    Custom,
}

#[derive(Debug, Clone)]
pub struct BatchDialogState {
    pub open: bool,
    pub kind: BatchActionKind,
    pub paths: Vec<String>,
    pub stats: EligibilityStats,

    // Shared output options
    pub output_mode: BatchOutputMode,
    pub output_folder: String,
    pub jpeg_quality: u8,

    // Rotate
    pub rotate_angle: BatchRotateAngle,

    // Flip
    pub flip_axis: BatchFlipAxis,

    // Resize
    pub resize_mode: BatchResizeMode,
    pub resize_width: u32,
    pub resize_height: u32,
    pub resize_resample: BatchResample,
    pub pad_color_choice: PadColorChoice,
    pub pad_custom_rgb: [u8; 3],
    pub pad_picker_open: bool,

    // Crop
    pub crop_coord_mode: BatchCropCoordMode,
    pub crop_unit: BatchCropUnit,
    pub crop_x: u32,
    pub crop_y: u32,
    pub crop_anchor: BatchCropAnchor,
    pub crop_width: u32,
    pub crop_height: u32,
}

impl Default for BatchDialogState {
    fn default() -> Self {
        Self {
            open: false,
            kind: BatchActionKind::Rotate,
            paths: Vec::new(),
            stats: EligibilityStats {
                total: 0,
                eligible: 0,
                skipped_dirs: 0,
                skipped_unsupported: 0,
            },
            output_mode: BatchOutputMode::OverwriteWithBackup,
            output_folder: String::new(),
            jpeg_quality: 94,
            rotate_angle: BatchRotateAngle::Cw90,
            flip_axis: BatchFlipAxis::Horizontal,
            resize_mode: BatchResizeMode::PadKeepAspect,
            resize_width: 1080,
            resize_height: 1080,
            resize_resample: BatchResample::Lanczos,
            pad_color_choice: PadColorChoice::Black,
            pad_custom_rgb: [37, 99, 235],
            pad_picker_open: false,
            crop_coord_mode: BatchCropCoordMode::Anchor,
            crop_unit: BatchCropUnit::Pixels,
            crop_x: 0,
            crop_y: 0,
            crop_anchor: BatchCropAnchor::Center,
            crop_width: 512,
            crop_height: 512,
        }
    }
}

impl BatchDialogState {
    pub fn open_for(&mut self, kind: BatchActionKind, paths: Vec<String>) {
        self.kind = kind;
        self.stats = EligibilityStats::from_paths(&paths);
        self.paths = paths;
        self.pad_picker_open = false;
        self.open = true;
    }

    pub fn effective_pad_rgba(&self) -> [u8; 4] {
        match self.pad_color_choice {
            PadColorChoice::Transparent => [0, 0, 0, 0],
            PadColorChoice::White => [255, 255, 255, 255],
            PadColorChoice::Black => [0, 0, 0, 255],
            PadColorChoice::Custom => [
                self.pad_custom_rgb[0],
                self.pad_custom_rgb[1],
                self.pad_custom_rgb[2],
                255,
            ],
        }
    }

    fn output_options(&self) -> BatchOutputOptions {
        BatchOutputOptions {
            mode: self.output_mode,
            output_folder: (self.output_mode == BatchOutputMode::OutputFolder)
                .then(|| self.output_folder.trim().to_owned())
                .filter(|s| !s.is_empty()),
            jpeg_quality: self.jpeg_quality.clamp(1, 100),
        }
    }

    fn can_confirm(&self) -> bool {
        if self.stats.eligible == 0 {
            return false;
        }
        if self.output_mode == BatchOutputMode::OutputFolder && self.output_folder.trim().is_empty()
        {
            return false;
        }
        match self.kind {
            BatchActionKind::Rotate | BatchActionKind::Flip => true,
            BatchActionKind::Resize => self.resize_width >= 1 && self.resize_height >= 1,
            BatchActionKind::Crop => {
                if self.crop_width == 0 || self.crop_height == 0 {
                    return false;
                }
                if self.crop_unit == BatchCropUnit::Percent {
                    self.crop_width <= 100 && self.crop_height <= 100
                } else {
                    true
                }
            }
        }
    }

    fn build_command(&self) -> ManagerCommand {
        let output = self.output_options();
        match self.kind {
            BatchActionKind::Rotate => ManagerCommand::BatchRotate {
                paths: self.paths.clone(),
                angle: self.rotate_angle,
                output,
            },
            BatchActionKind::Flip => ManagerCommand::BatchFlip {
                paths: self.paths.clone(),
                axis: self.flip_axis,
                output,
            },
            BatchActionKind::Resize => ManagerCommand::BatchResize {
                paths: self.paths.clone(),
                mode: self.resize_mode,
                width: self.resize_width,
                height: self.resize_height,
                resample: self.resize_resample,
                pad_color_rgba: self.effective_pad_rgba(),
                output,
            },
            BatchActionKind::Crop => ManagerCommand::BatchCrop {
                paths: self.paths.clone(),
                coord_mode: self.crop_coord_mode,
                unit: self.crop_unit,
                x: self.crop_x,
                y: self.crop_y,
                anchor: self.crop_anchor,
                width: self.crop_width,
                height: self.crop_height,
                output,
            },
        }
    }
}

#[derive(Debug, Default)]
pub struct BatchDialogOutcome {
    pub command: Option<ManagerCommand>,
    pub pick_output_folder: bool,
    pub dialog_rect: Option<egui::Rect>,
}

fn render_output_controls(ui: &mut Ui, st: &mut BatchDialogState, pick_folder: &mut bool) {
    ui.add_space(DesignTokens::SPACE_XS);
    ui.separator();
    ui.add_space(DesignTokens::SPACE_XS);

    let out_opts = [
        SegmentOption {
            id: "overwrite",
            label: "Overwrite",
            icon: None,
            tooltip: "Backup original (.bak) and overwrite in place",
        },
        SegmentOption {
            id: "alongside",
            label: "Alongside",
            icon: None,
            tooltip: "Save new file next to each original",
        },
        SegmentOption {
            id: "folder",
            label: "Folder",
            icon: None,
            tooltip: "Save outputs into a target folder",
        },
    ];
    let cur = match st.output_mode {
        BatchOutputMode::OverwriteWithBackup => 0,
        BatchOutputMode::SaveAlongside => 1,
        BatchOutputMode::OutputFolder => 2,
    };
    setting_row(ui, "Output", |ui, width| {
        let out = segmented_control_sized(ui, &out_opts, cur, width, DesignTokens::CONTROL_HEIGHT);
        if let Some(sel) = out.clicked_index {
            st.output_mode = match sel {
                0 => BatchOutputMode::OverwriteWithBackup,
                1 => BatchOutputMode::SaveAlongside,
                _ => BatchOutputMode::OutputFolder,
            };
        }
    });

    if st.output_mode == BatchOutputMode::OutputFolder {
        ui.add_space(DesignTokens::SPACE_XS);
        setting_row(ui, "Target Folder", |ui, width| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                let btn_w = 74.0;
                let edit_w = (width - btn_w - DesignTokens::SPACE_XS).max(80.0);
                ui.add_sized(
                    Vec2::new(edit_w, DesignTokens::CONTROL_HEIGHT),
                    TextEdit::singleline(&mut st.output_folder).hint_text("/path/to/output"),
                );
                if button(
                    ui,
                    "Browse…",
                    Some(Icon::Folder),
                    comp_egui_kit::ButtonVariant::Secondary,
                    true,
                )
                .clicked()
                {
                    *pick_folder = true;
                }
            });
        });
    }
}

fn render_u32_pair_row(
    ui: &mut Ui,
    label: &str,
    a_lbl: &str,
    a: &mut u32,
    b_lbl: &str,
    b: &mut u32,
    max_val: u32,
) {
    let pal = active_palette(ui.ctx());
    setting_row(ui, label, |ui, width| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
            let half = ((width - 42.0) * 0.5).max(52.0);
            ui.label(
                RichText::new(a_lbl)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );
            let mut a_str = a.to_string();
            if ui
                .add_sized(
                    Vec2::new(half, DesignTokens::CONTROL_HEIGHT),
                    TextEdit::singleline(&mut a_str),
                )
                .changed()
                && let Ok(v) = a_str.trim().parse::<u32>()
            {
                *a = v.min(max_val);
            }
            ui.label(
                RichText::new(b_lbl)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_secondary),
            );
            let mut b_str = b.to_string();
            if ui
                .add_sized(
                    Vec2::new(half, DesignTokens::CONTROL_HEIGHT),
                    TextEdit::singleline(&mut b_str),
                )
                .changed()
                && let Ok(v) = b_str.trim().parse::<u32>()
            {
                *b = v.min(max_val);
            }
        });
    });
}

fn render_anchor_grid(ui: &mut Ui, selected: &mut BatchCropAnchor) {
    let pal = active_palette(ui.ctx());
    type AnchorCell = (BatchCropAnchor, f32, f32, &'static str);
    let rows: [[AnchorCell; 3]; 3] = [
        [
            (BatchCropAnchor::TopLeft, -1.0, -1.0, "Top-Left"),
            (BatchCropAnchor::TopCenter, 0.0, -1.0, "Top-Center"),
            (BatchCropAnchor::TopRight, 1.0, -1.0, "Top-Right"),
        ],
        [
            (BatchCropAnchor::MiddleLeft, -1.0, 0.0, "Middle-Left"),
            (BatchCropAnchor::Center, 0.0, 0.0, "Center"),
            (BatchCropAnchor::MiddleRight, 1.0, 0.0, "Middle-Right"),
        ],
        [
            (BatchCropAnchor::BottomLeft, -1.0, 1.0, "Bottom-Left"),
            (BatchCropAnchor::BottomCenter, 0.0, 1.0, "Bottom-Center"),
            (BatchCropAnchor::BottomRight, 1.0, 1.0, "Bottom-Right"),
        ],
    ];
    setting_row(ui, "Anchor", |ui, _width| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(DesignTokens::SPACE_XS);
            for row in rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                    for (anc, dx, dy, tip) in row {
                        let is_sel = *selected == anc;
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(34.0, 26.0), egui::Sense::click());
                        let fill = if is_sel {
                            pal.accent
                        } else if resp.hovered() {
                            pal.bg_hover
                        } else {
                            pal.bg_elevated
                        };
                        let border = if is_sel { pal.accent } else { pal.border };
                        let fg = if is_sel {
                            egui::Color32::WHITE
                        } else {
                            pal.text_primary
                        };
                        let p = ui.painter();
                        p.rect(
                            rect,
                            egui::CornerRadius::same(DesignTokens::RADIUS_SM),
                            fill,
                            egui::Stroke::new(1.0, border),
                            egui::StrokeKind::Inside,
                        );
                        let c = rect.center();
                        if dx == 0.0 && dy == 0.0 {
                            p.circle_filled(c, 3.0, fg);
                        } else {
                            let len = (dx * dx + dy * dy).sqrt();
                            let ux = dx / len;
                            let uy = dy / len;
                            let tail = egui::pos2(c.x - ux * 4.5, c.y - uy * 4.5);
                            let head = egui::pos2(c.x + ux * 4.5, c.y + uy * 4.5);
                            let px = -uy;
                            let py = ux;
                            let wing1 = egui::pos2(
                                head.x - ux * 3.5 + px * 3.0,
                                head.y - uy * 3.5 + py * 3.0,
                            );
                            let wing2 = egui::pos2(
                                head.x - ux * 3.5 - px * 3.0,
                                head.y - uy * 3.5 - py * 3.0,
                            );
                            let stroke = egui::Stroke::new(1.5, fg);
                            p.line_segment([tail, head], stroke);
                            p.line_segment([head, wing1], stroke);
                            p.line_segment([head, wing2], stroke);
                        }
                        if resp.on_hover_text(tip).clicked() {
                            *selected = anc;
                        }
                    }
                });
            }
        });
    });
}

/// Percentage presets for Crop when `Unit == Percent`.
const PERCENT_CROP_PRESETS: [(&str, u32, u32); 8] = [
    ("Full", 100, 100),
    ("90% Trim", 90, 90),
    ("80% Trim", 80, 80),
    ("75% Box", 75, 75),
    ("50% Box", 50, 50),
    ("16:9 Strip", 100, 56),
    ("4:3 Strip", 100, 75),
    ("3:2 Strip", 100, 67),
];

fn render_pixel_size_preset_row(ui: &mut Ui, id_salt: &str, width: &mut u32, height: &mut u32) {
    let cur = (*width, *height);
    let selected_text = PAPER_PRESETS
        .iter()
        .chain(STANDARD_SIZE_PRESETS.iter())
        .chain(LORA_1024.iter())
        .chain(LORA_768.iter())
        .find(|p| (p.width, p.height) == cur)
        .map_or_else(
            || format!("Custom · {} × {}", cur.0, cur.1),
            |p| format!("{} · {}", p.label, p.dimensions_text()),
        );
    let pal = active_palette(ui.ctx());
    setting_row(ui, "Preset", |ui, ctrl_w| {
        ComboBox::from_id_salt(id_salt)
            .width(ctrl_w)
            .truncate()
            .selected_text(&selected_text)
            .show_ui(ui, |ui| {
                ui.label(
                    RichText::new("Paper (300 DPI)")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &PAPER_PRESETS {
                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                    if ui
                        .selectable_label((p.width, p.height) == cur, lbl)
                        .clicked()
                    {
                        *width = p.width;
                        *height = p.height;
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new("Standard")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &STANDARD_SIZE_PRESETS {
                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                    if ui
                        .selectable_label((p.width, p.height) == cur, lbl)
                        .clicked()
                    {
                        *width = p.width;
                        *height = p.height;
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new("1024 Bucket")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &LORA_1024 {
                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                    if ui
                        .selectable_label((p.width, p.height) == cur, lbl)
                        .clicked()
                    {
                        *width = p.width;
                        *height = p.height;
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new("768 Bucket")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
                for p in &LORA_768 {
                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                    if ui
                        .selectable_label((p.width, p.height) == cur, lbl)
                        .clicked()
                    {
                        *width = p.width;
                        *height = p.height;
                    }
                }
            });
    });
}

fn render_percent_crop_preset_row(ui: &mut Ui, id_salt: &str, width: &mut u32, height: &mut u32) {
    let cur = (*width, *height);
    let selected_text = PERCENT_CROP_PRESETS
        .iter()
        .find(|(_, w, h)| (*w, *h) == cur)
        .map_or_else(
            || format!("Custom · {}% × {}%", cur.0, cur.1),
            |(label, w, h)| format!("{label} · {w}% × {h}%"),
        );
    setting_row(ui, "Preset", |ui, ctrl_w| {
        ComboBox::from_id_salt(id_salt)
            .width(ctrl_w)
            .truncate()
            .selected_text(&selected_text)
            .show_ui(ui, |ui| {
                for &(label, w, h) in &PERCENT_CROP_PRESETS {
                    let lbl = format!("{label} · {w}% × {h}%");
                    if ui.selectable_label((w, h) == cur, lbl).clicked() {
                        *width = w;
                        *height = h;
                    }
                }
            });
    });
}

/// Render the currently active separated batch dialog (if open).
pub fn render_batch_dialog(ctx: &Context, st: &mut BatchDialogState) -> BatchDialogOutcome {
    let mut outcome = BatchDialogOutcome::default();
    if !st.open {
        return outcome;
    }

    // Secondary HSV color picker renders on `Order::Tooltip` above the modal dialog (`Order::Foreground`).
    if st.pad_picker_open {
        let picker = color_picker_dialog(
            ctx,
            "manager_batch_pad_color",
            &mut st.pad_picker_open,
            &mut st.pad_custom_rgb,
        );
        if picker.applied {
            st.pad_color_choice = PadColorChoice::Custom;
        }
    }

    let (id_salt, title, fixed_height, confirm_label) = match st.kind {
        BatchActionKind::Rotate => ("batch_rotate_dialog", "Rotate", 276.0, "Rotate"),
        BatchActionKind::Flip => ("batch_flip_dialog", "Flip", 276.0, "Flip"),
        BatchActionKind::Resize => ("batch_resize_dialog", "Resize", 440.0, "Resize"),
        BatchActionKind::Crop => ("batch_crop_dialog", "Crop", 496.0, "Crop"),
    };

    let can_confirm = st.can_confirm();
    let right_buttons = [
        DialogFooterButton::new(DialogAction::Ok, confirm_label, ButtonVariant::Primary)
            .with_enabled(can_confirm),
        DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary),
    ];
    let footer = DialogFooterSpec {
        left_buttons: Vec::new(),
        right_buttons: right_buttons.to_vec(),
    };

    let mut pick_folder = false;
    let mut open = st.open;
    let modal_out = modal_dialog_with_footer_opts(
        ctx,
        title,
        460.0,
        &mut open,
        &footer,
        ModalDialogOptions {
            id_salt: Some(id_salt),
            fixed_height: Some(fixed_height),
            ..Default::default()
        },
        |ui| {
            match st.kind {
                BatchActionKind::Rotate => {
                    let opts = [
                        SegmentOption {
                            id: "cw90",
                            label: "90° CW",
                            icon: None,
                            tooltip: "Rotate 90° clockwise",
                        },
                        SegmentOption {
                            id: "deg180",
                            label: "180°",
                            icon: None,
                            tooltip: "Rotate 180°",
                        },
                        SegmentOption {
                            id: "ccw90",
                            label: "90° CCW",
                            icon: None,
                            tooltip: "Rotate 90° counter-clockwise",
                        },
                    ];
                    let cur = match st.rotate_angle {
                        BatchRotateAngle::Cw90 => 0,
                        BatchRotateAngle::Deg180 => 1,
                        BatchRotateAngle::Ccw90 => 2,
                    };
                    setting_row(ui, "Angle", |ui, width| {
                        let res = segmented_control_sized(
                            ui,
                            &opts,
                            cur,
                            width,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(sel) = res.clicked_index {
                            st.rotate_angle = match sel {
                                0 => BatchRotateAngle::Cw90,
                                1 => BatchRotateAngle::Deg180,
                                _ => BatchRotateAngle::Ccw90,
                            };
                        }
                    });
                }
                BatchActionKind::Flip => {
                    let opts = [
                        SegmentOption {
                            id: "h",
                            label: "Horizontal",
                            icon: None,
                            tooltip: "Mirror left to right",
                        },
                        SegmentOption {
                            id: "v",
                            label: "Vertical",
                            icon: None,
                            tooltip: "Mirror top to bottom",
                        },
                        SegmentOption {
                            id: "both",
                            label: "Both",
                            icon: None,
                            tooltip: "Mirror both axes",
                        },
                    ];
                    let cur = match st.flip_axis {
                        BatchFlipAxis::Horizontal => 0,
                        BatchFlipAxis::Vertical => 1,
                        BatchFlipAxis::Both => 2,
                    };
                    setting_row(ui, "Direction", |ui, width| {
                        let res = segmented_control_sized(
                            ui,
                            &opts,
                            cur,
                            width,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(sel) = res.clicked_index {
                            st.flip_axis = match sel {
                                0 => BatchFlipAxis::Horizontal,
                                1 => BatchFlipAxis::Vertical,
                                _ => BatchFlipAxis::Both,
                            };
                        }
                    });
                }
                BatchActionKind::Resize => {
                    let mode_opts = [
                        SegmentOption {
                            id: "fit",
                            label: "Fit",
                            icon: None,
                            tooltip: "Fit inside W×H keeping aspect ratio",
                        },
                        SegmentOption {
                            id: "pad",
                            label: "Fill & Pad",
                            icon: None,
                            tooltip: "Keep aspect ratio and pad remaining area with color",
                        },
                        SegmentOption {
                            id: "stretch",
                            label: "Stretch",
                            icon: None,
                            tooltip: "Resize to exact W×H",
                        },
                    ];
                    let cur_mode = match st.resize_mode {
                        BatchResizeMode::FitKeepAspect => 0,
                        BatchResizeMode::PadKeepAspect => 1,
                        BatchResizeMode::StretchExact => 2,
                    };
                    setting_row(ui, "Mode", |ui, width| {
                        let res = segmented_control_sized(
                            ui,
                            &mode_opts,
                            cur_mode,
                            width,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(sel) = res.clicked_index {
                            st.resize_mode = match sel {
                                0 => BatchResizeMode::FitKeepAspect,
                                1 => BatchResizeMode::PadKeepAspect,
                                _ => BatchResizeMode::StretchExact,
                            };
                        }
                    });
                    ui.add_space(DesignTokens::SPACE_XS);
                    render_pixel_size_preset_row(
                        ui,
                        "batch_resize_size_preset",
                        &mut st.resize_width,
                        &mut st.resize_height,
                    );
                    ui.add_space(DesignTokens::SPACE_XS);
                    setting_dimensions_row(
                        ui,
                        "Size (px)",
                        &mut st.resize_width,
                        1..=32_768,
                        &mut st.resize_height,
                        1..=32_768,
                        "px",
                    );
                    ui.add_space(DesignTokens::SPACE_XS);

                    // Pad fill color dropdown (enabled when Fill & Pad is selected).
                    let pad_enabled = st.resize_mode == BatchResizeMode::PadKeepAspect;
                    ui.add_enabled_ui(pad_enabled, |ui| {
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
                                swatch_rgb: Some(st.pad_custom_rgb),
                                is_checkerboard: false,
                                is_custom: true,
                            },
                        ];
                        let sel_idx = match st.pad_color_choice {
                            PadColorChoice::Transparent => 0,
                            PadColorChoice::White => 1,
                            PadColorChoice::Black => 2,
                            PadColorChoice::Custom => 3,
                        };
                        setting_row(ui, "Pad Color", |ui, width| {
                            let dd = preset_color_dropdown(
                                ui,
                                "batch_resize_pad_color",
                                &presets,
                                sel_idx,
                                st.pad_custom_rgb,
                                width,
                            );
                            if dd.open_custom_picker {
                                st.pad_picker_open = true;
                            }
                            if let Some(new_idx) = dd.selected_index {
                                st.pad_color_choice = match new_idx {
                                    0 => PadColorChoice::Transparent,
                                    1 => PadColorChoice::White,
                                    2 => PadColorChoice::Black,
                                    _ => PadColorChoice::Custom,
                                };
                            }
                        });
                    });
                    ui.add_space(DesignTokens::SPACE_XS);

                    setting_row(ui, "Resample", |ui, width| {
                        let cur_lbl = match st.resize_resample {
                            BatchResample::Nearest => "Nearest",
                            BatchResample::Bilinear => "Bilinear",
                            BatchResample::Bicubic => "Bicubic",
                            BatchResample::Gaussian => "Gaussian",
                            BatchResample::Lanczos => "Lanczos",
                        };
                        ComboBox::from_id_salt("batch_resize_resample")
                            .width(width)
                            .selected_text(cur_lbl)
                            .show_ui(ui, |ui| {
                                for (val, name) in [
                                    (BatchResample::Lanczos, "Lanczos"),
                                    (BatchResample::Bicubic, "Bicubic"),
                                    (BatchResample::Bilinear, "Bilinear"),
                                    (BatchResample::Gaussian, "Gaussian"),
                                    (BatchResample::Nearest, "Nearest"),
                                ] {
                                    ui.selectable_value(&mut st.resize_resample, val, name);
                                }
                            });
                    });
                }
                BatchActionKind::Crop => {
                    let coord_opts = [
                        SegmentOption {
                            id: "xy",
                            label: "X / Y",
                            icon: None,
                            tooltip: "Explicit top-left X/Y offset + size",
                        },
                        SegmentOption {
                            id: "anchor",
                            label: "Anchor",
                            icon: None,
                            tooltip: "9-point anchor position + size",
                        },
                    ];
                    let cur_coord = match st.crop_coord_mode {
                        BatchCropCoordMode::Xy => 0,
                        BatchCropCoordMode::Anchor => 1,
                    };
                    setting_row(ui, "Coordinates", |ui, width| {
                        let res = segmented_control_sized(
                            ui,
                            &coord_opts,
                            cur_coord,
                            width,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(sel) = res.clicked_index {
                            st.crop_coord_mode = match sel {
                                0 => BatchCropCoordMode::Xy,
                                _ => BatchCropCoordMode::Anchor,
                            };
                        }
                    });
                    ui.add_space(DesignTokens::SPACE_XS);

                    let unit_opts = [
                        SegmentOption {
                            id: "px",
                            label: "Pixels (px)",
                            icon: None,
                            tooltip: "Absolute pixel coordinates and dimensions",
                        },
                        SegmentOption {
                            id: "pct",
                            label: "Percent (%)",
                            icon: None,
                            tooltip: "Percentage of each image's dimensions",
                        },
                    ];
                    let cur_unit = match st.crop_unit {
                        BatchCropUnit::Pixels => 0,
                        BatchCropUnit::Percent => 1,
                    };
                    setting_row(ui, "Unit", |ui, width| {
                        let res = segmented_control_sized(
                            ui,
                            &unit_opts,
                            cur_unit,
                            width,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(sel) = res.clicked_index {
                            st.crop_unit = match sel {
                                0 => BatchCropUnit::Pixels,
                                _ => BatchCropUnit::Percent,
                            };
                            if st.crop_unit == BatchCropUnit::Percent {
                                st.crop_width = st.crop_width.clamp(1, 100);
                                st.crop_height = st.crop_height.clamp(1, 100);
                                st.crop_x = st.crop_x.min(99);
                                st.crop_y = st.crop_y.min(99);
                            }
                        }
                    });
                    ui.add_space(DesignTokens::SPACE_XS);

                    let max_val = match st.crop_unit {
                        BatchCropUnit::Pixels => 32_768,
                        BatchCropUnit::Percent => 100,
                    };
                    match st.crop_coord_mode {
                        BatchCropCoordMode::Xy => {
                            render_u32_pair_row(
                                ui,
                                "Origin",
                                "X",
                                &mut st.crop_x,
                                "Y",
                                &mut st.crop_y,
                                max_val,
                            );
                        }
                        BatchCropCoordMode::Anchor => {
                            render_anchor_grid(ui, &mut st.crop_anchor);
                        }
                    }
                    ui.add_space(DesignTokens::SPACE_XS);
                    match st.crop_unit {
                        BatchCropUnit::Pixels => {
                            render_pixel_size_preset_row(
                                ui,
                                "batch_crop_size_preset_px",
                                &mut st.crop_width,
                                &mut st.crop_height,
                            );
                        }
                        BatchCropUnit::Percent => {
                            render_percent_crop_preset_row(
                                ui,
                                "batch_crop_size_preset_pct",
                                &mut st.crop_width,
                                &mut st.crop_height,
                            );
                        }
                    }
                    ui.add_space(DesignTokens::SPACE_XS);
                    render_u32_pair_row(
                        ui,
                        "Size",
                        "W",
                        &mut st.crop_width,
                        "H",
                        &mut st.crop_height,
                        max_val,
                    );
                }
            }

            render_output_controls(ui, st, &mut pick_folder);
        },
    );

    outcome.pick_output_folder = pick_folder;
    if let Some(out) = modal_out {
        outcome.dialog_rect = out.dialog_rect;
        match out.action {
            Some(DialogAction::Ok) if can_confirm => {
                outcome.command = Some(st.build_command());
                open = false;
            }
            Some(DialogAction::Cancel) => {
                open = false;
            }
            _ => {}
        }
    }
    st.open = open;
    if !st.open {
        st.pad_picker_open = false;
    }
    outcome
}
