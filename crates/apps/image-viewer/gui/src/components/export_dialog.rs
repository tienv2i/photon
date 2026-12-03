//! Export / Save-as-PDF / Print modal.
//!
//! One dialog covers both entry points so the pixel pipeline, PDF layout controls, and CUPS
//! destination list are shared. Everything here is a *staged draft*: `OK` emits either an
//! `ExportImage` or a `PrintImage` command, and the actual encoding/writing happens in
//! `viewer-core` so GUI, `viewerctl`, and headless produce identical bytes.

use std::path::PathBuf;

use comp_egui_kit::{
    ButtonVariant, DesignTokens, DialogAction, DialogFooterButton, DialogFooterSpec,
    FileFilterSpec, InlineNoticeTone, InputActionSizing, ModalDialogOptions, SegmentOption,
    active_palette, format_bytes, inline_notice_banner, modal_dialog_with_footer_opts,
    section_heading, segmented_control_sized, setting_input_action_row, setting_row,
    setting_toggle_row, truncated_label,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use comp_image::ColorAdjustParams;
use egui::{Context, Ui};
use viewer_protocol::{
    ViewerAlphaMatte, ViewerColorAdjust, ViewerCommand, ViewerEditRequest, ViewerExportFormat,
    ViewerExportOptions, ViewerExportRequest, ViewerPdfFit, ViewerPdfLayout, ViewerPdfPaper,
    ViewerPngCompression, ViewerPngFilter, ViewerPrintDestination, ViewerPrintRequest, ViewerState,
    ViewerTiffCompression,
};

use super::quick_edit_panel::QuickEditDraft;

/// Source size of the current frame (`None` until the image is decoded).
fn source_size(state: &ViewerState) -> Option<[u32; 2]> {
    match state.load_status {
        viewer_protocol::LoadStatus::Ready => {
            state.image_info.as_ref().map(|i| [i.width, i.height])
        }
        _ => None,
    }
}

/// Which operation the dialog performs on `OK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMode {
    Export,
    Print,
}

/// Staged dialog state (owned by `ViewerEguiApp`, never persisted).
#[derive(Debug, Clone)]
pub struct ExportDialogDraft {
    pub mode: ExportMode,
    pub output: String,
    pub format: ViewerExportFormat,
    pub quality: u8,
    pub options: ViewerExportOptions,
    pub paper: ViewerPdfPaper,
    pub fit: ViewerPdfFit,
    pub margin_pt: f32,
    /// Selected CUPS queue (`None` = system default).
    pub printer: Option<String>,
    /// Keep the generated PDF next to the image instead of a scratch file.
    pub keep_pdf: bool,
    /// Dedicated output path for `Print → Also save generated PDF` (isolated from `output`).
    pub print_pdf_path: String,
    /// `true` once the user typed/picked `print_pdf_path`.
    pub print_pdf_edited: bool,
    /// Bake the viewer's display rotation/flip into the output.
    pub include_view_transform: bool,
    /// Bake the Color & Light session adjustments.
    pub include_color_adjust: bool,
    /// `true` once the user picked an Export destination manually, so we stop auto-filling.
    pub output_edited: bool,
}

impl Default for ExportDialogDraft {
    fn default() -> Self {
        Self {
            mode: ExportMode::Export,
            output: String::new(),
            format: ViewerExportFormat::Png,
            quality: 90,
            options: ViewerExportOptions::default(),
            paper: ViewerPdfPaper::A4,
            fit: ViewerPdfFit::Contain,
            margin_pt: 18.0,
            printer: None,
            keep_pdf: false,
            print_pdf_path: String::new(),
            print_pdf_edited: false,
            include_view_transform: true,
            include_color_adjust: true,
            output_edited: false,
        }
    }
}

pub fn to_color_dto(params: Option<&ColorAdjustParams>) -> Option<ViewerColorAdjust> {
    let p = params.filter(|p| !p.is_identity())?;
    Some(ViewerColorAdjust {
        exposure: p.exposure,
        brightness: p.brightness,
        contrast: p.contrast,
        highlights: p.highlights,
        shadows: p.shadows,
        saturation: p.saturation,
        warmth: p.warmth,
        tint: p.tint,
    })
}

impl ExportDialogDraft {
    /// Default output file for the active image: `<stem>-edited.<ext>` beside the source.
    pub fn suggested_output(state: &ViewerState, format: ViewerExportFormat) -> String {
        let source = state.current_path.as_deref().unwrap_or("image.png");
        let path = PathBuf::from(source);
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
        let ext = format.extension();
        let name = format!("{stem}-edited.{ext}");
        match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => {
                dir.join(name).to_string_lossy().into_owned()
            }
            _ => name,
        }
    }

    /// Recompute `output` / `print_pdf_path` after opening or changing format when unedited.
    pub fn refresh_suggested_path(&mut self, state: &ViewerState) {
        if !self.output_edited {
            self.output = Self::suggested_output(state, self.format);
        }
        if !self.print_pdf_edited {
            self.print_pdf_path = Self::suggested_output(state, ViewerExportFormat::Pdf);
        }
    }

    pub fn layout(&self) -> ViewerPdfLayout {
        ViewerPdfLayout {
            paper: self.paper,
            fit: self.fit,
            margin_pt: self.margin_pt,
        }
        .sanitized()
    }

    /// Staged Quick Edit ops + optional Color & Light adjustments to add on top of the committed
    /// stack.
    pub fn edit_request(
        &self,
        state: &ViewerState,
        staged: &QuickEditDraft,
        color: Option<&ColorAdjustParams>,
    ) -> ViewerEditRequest {
        let color_dto = if self.include_color_adjust {
            to_color_dto(color)
        } else {
            None
        };
        ViewerEditRequest {
            ops: crate::components::quick_edit_panel::staged_ops(staged, source_size(state)),
            include_view_transform: self.include_view_transform,
            include_color_adjust: self.include_color_adjust,
            color: color_dto,
        }
        .sanitized()
    }

    /// Build the command emitted on `OK` (or `None` when the draft is not actionable).
    pub fn build_command(
        &self,
        state: &ViewerState,
        staged: &QuickEditDraft,
        color: Option<&ColorAdjustParams>,
    ) -> Option<ViewerCommand> {
        let edits = self.edit_request(state, staged, color);
        let layout = self.layout();
        match self.mode {
            ExportMode::Export => {
                if self.output.trim().is_empty() {
                    return None;
                }
                Some(ViewerCommand::ExportImage {
                    request: ViewerExportRequest {
                        path: self.output.trim().to_owned(),
                        format: self.format,
                        quality: self.quality,
                        options: self.options.sanitized(),
                        layout,
                        edits,
                    },
                })
            }
            ExportMode::Print => Some(ViewerCommand::PrintImage {
                request: ViewerPrintRequest {
                    printer: self.printer.clone(),
                    pdf_path: self.keep_pdf.then(|| {
                        default_print_pdf_path(&self.print_pdf_path, state.current_path.as_deref())
                    }),
                    layout,
                    edits,
                    pages: None,
                },
            }),
        }
    }
}

/// Native-dialog filters for the selected export format (active format first).
pub fn file_filters(format: ViewerExportFormat) -> Vec<FileFilterSpec> {
    let mut out = Vec::with_capacity(2);
    out.push(FileFilterSpec {
        name: format!("{} image", format.label()),
        extensions: vec![format.extension().to_owned()],
    });
    let others: Vec<String> = ViewerExportFormat::ALL
        .iter()
        .filter(|f| **f != format)
        .map(|f| f.extension().to_owned())
        .collect();
    out.push(FileFilterSpec {
        name: "All supported images".to_owned(),
        extensions: others,
    });
    out
}

fn default_print_pdf_path(output: &str, source: Option<&str>) -> String {
    if !output.trim().is_empty() {
        let path = PathBuf::from(output.trim());
        if path.extension().and_then(|e| e.to_str()) == Some("pdf") {
            return path.to_string_lossy().into_owned();
        }
        return path.with_extension("pdf").to_string_lossy().into_owned();
    }
    match source {
        Some(source) => PathBuf::from(source)
            .with_extension("pdf")
            .to_string_lossy()
            .into_owned(),
        None => "photon-print.pdf".to_owned(),
    }
}

/// What one frame of the dialog produced.
#[derive(Debug, Default)]
pub struct ExportDialogOutcome {
    /// Command to dispatch (only on `OK`).
    pub command: Option<ViewerCommand>,
    /// The user pressed `Choose File…`; the caller should open a native Save-As picker.
    pub browse_requested: bool,
    /// The user dismissed the dialog (`Cancel` / close button): nothing to dispatch.
    pub closed: bool,
}

/// Everything one frame of the dialog needs from the app.
pub struct ExportDialogCtx<'a> {
    /// Native Save-As picker state; `*open` is flipped by the dialog lifecycle.
    pub open: &'a mut bool,
    pub draft: &'a mut ExportDialogDraft,
    pub state: &'a ViewerState,
    /// Staged (unapplied) Quick Edit draft, exported in addition to the committed stack.
    pub staged: &'a QuickEditDraft,
    /// Active Color & Light session adjustments (baked when `include_color_adjust` is enabled).
    pub color: Option<&'a ColorAdjustParams>,
    /// Discovered CUPS queues (`None` until `PrintDestinations` resolves).
    pub destinations: Option<&'a [ViewerPrintDestination]>,
    pub cups_available: bool,
}

/// Draw the dialog. Returns what the caller should act on this frame.
pub fn render_export_dialog(
    ctx: &Context,
    dialog: ExportDialogCtx<'_>,
    semantics: &mut SemanticCollector,
) -> Option<ExportDialogOutcome> {
    let ExportDialogCtx {
        open,
        draft,
        state,
        staged,
        color,
        destinations,
        cups_available,
    } = dialog;
    let pal = active_palette(ctx);
    let title = match draft.mode {
        ExportMode::Export => "Export Image",
        ExportMode::Print => "Print Image",
    };
    let ok_label = match draft.mode {
        ExportMode::Export => "Export",
        ExportMode::Print => "Print",
    };
    let pre_can_confirm = out_body_can_confirm(draft, destinations, cups_available);
    let footer = DialogFooterSpec {
        left_buttons: vec![DialogFooterButton::new(
            DialogAction::RestoreDefault,
            "Reset",
            ButtonVariant::Secondary,
        )],
        right_buttons: vec![
            DialogFooterButton::new(DialogAction::Ok, ok_label, ButtonVariant::Primary)
                .with_enabled(pre_can_confirm),
            DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary),
        ],
    };
    let mut draft_out = draft.clone();
    let mut body = BodyOutcome::default();
    let outcome = modal_dialog_with_footer_opts(
        ctx,
        title,
        520.0,
        open,
        &footer,
        ModalDialogOptions {
            id_salt: Some("viewer_export_print_modal"),
            fixed_height: Some(500.0),
            ..Default::default()
        },
        |ui| {
            body = render_body(
                ui,
                &mut draft_out,
                state,
                destinations,
                cups_available,
                semantics,
                &pal,
            );
        },
    )?;

    // Keep the caller's draft in sync with any edits made this frame.
    let body_ok = out_body_can_confirm(&draft_out, destinations, cups_available);
    *draft = draft_out;

    // Footer/dialog nodes so `viewerctl debug action` can drive the modal like Settings.
    for &(act, rect) in &outcome.button_rects {
        let (id, label, enabled) = match act {
            DialogAction::RestoreDefault => ("export-btn-reset", "Reset", true),
            DialogAction::Ok => ("export-btn-ok", ok_label, body_ok),
            DialogAction::Cancel => ("export-btn-cancel", "Cancel", true),
            DialogAction::Apply | DialogAction::Extra(_) => continue,
        };
        semantics.push(ViewportSemanticNode {
            id: id.to_owned(),
            role: "button".to_owned(),
            label: label.to_owned(),
            rect: Some(rect),
            enabled,
            selected: false,
            visible: true,
            value: None,
        });
    }
    semantics.push(ViewportSemanticNode {
        id: "export-dialog".to_owned(),
        role: "dialog".to_owned(),
        label: title.to_owned(),
        rect: Some(outcome.dialog_rect.unwrap_or_else(|| ctx.content_rect())),
        enabled: true,
        selected: false,
        visible: true,
        value: Some(
            match draft.mode {
                ExportMode::Export => "export",
                ExportMode::Print => "print",
            }
            .to_owned(),
        ),
    });

    let mut out = ExportDialogOutcome {
        browse_requested: body.browse_requested,
        command: None,
        closed: false,
    };
    match outcome.action {
        Some(DialogAction::RestoreDefault) => {
            let mode = draft.mode;
            *draft = ExportDialogDraft {
                mode,
                ..Default::default()
            };
            draft.format = ViewerExportFormat::Png;
            draft.refresh_suggested_path(state);
        }
        Some(DialogAction::Ok) if body_ok => {
            out.command = draft.build_command(state, staged, color);
        }
        Some(DialogAction::Cancel) => {
            // Cancel closes the modal without emitting a command.
            out.closed = true;
            *open = false;
        }
        _ => {}
    }
    Some(out)
}

/// Side effects the body wants the caller to perform.
#[derive(Debug, Default)]
struct BodyOutcome {
    browse_requested: bool,
}

fn out_body_can_confirm(
    draft: &ExportDialogDraft,
    destinations: Option<&[ViewerPrintDestination]>,
    cups_available: bool,
) -> bool {
    match draft.mode {
        ExportMode::Export => !draft.output.trim().is_empty(),
        ExportMode::Print => cups_available && destinations.is_some_and(|d| !d.is_empty()),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    ui: &mut Ui,
    draft: &mut ExportDialogDraft,
    state: &ViewerState,
    destinations: Option<&[ViewerPrintDestination]>,
    cups_available: bool,
    semantics: &mut SemanticCollector,
    pal: &comp_egui_kit::PaletteTokens,
) -> BodyOutcome {
    let mut effects = BodyOutcome::default();
    let tabs = [
        SegmentOption {
            id: "export-mode-export",
            label: "Export File",
            icon: None,
            tooltip: "Write PNG / JPEG / WebP / TIFF / PDF",
        },
        SegmentOption {
            id: "export-mode-print",
            label: "Print",
            icon: None,
            tooltip: "Send a PDF to a CUPS queue via lp",
        },
    ];
    let selected = match draft.mode {
        ExportMode::Export => 0,
        ExportMode::Print => 1,
    };
    let seg_w = ui.available_width().max(220.0);
    let out = ui
        .push_id("export-mode", |ui| {
            segmented_control_sized(ui, &tabs, selected, seg_w, DesignTokens::CONTROL_HEIGHT)
        })
        .inner;
    semantics.record_response(
        "seg-export-mode",
        "segmented",
        "Export Mode",
        &out.response,
        false,
        Some(
            match draft.mode {
                ExportMode::Export => "export",
                ExportMode::Print => "print",
            }
            .to_owned(),
        ),
    );
    for (idx, opt) in tabs.iter().enumerate() {
        if let Some(&r) = out.item_rects.get(idx) {
            semantics.push_node(
                opt.id,
                "radio",
                opt.label,
                Some(r),
                true,
                idx == selected,
                None,
            );
        }
    }
    if let Some(idx) = out.clicked_index {
        let mode = if idx == 1 {
            ExportMode::Print
        } else {
            ExportMode::Export
        };
        if mode != draft.mode {
            draft.mode = mode;
            draft.refresh_suggested_path(state);
        }
    }
    ui.add_space(6.0);

    match draft.mode {
        ExportMode::Export => {
            setting_row(ui, "Format", |ui, ctrl_w| {
                let formats = ViewerExportFormat::ALL;
                let labels: Vec<&str> = formats.iter().map(|f| f.label()).collect();
                let mut sel = formats.iter().position(|f| *f == draft.format).unwrap_or(0);
                egui::ComboBox::from_id_salt("export-format-combo")
                    .selected_text(labels[sel])
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        for (idx, label) in labels.iter().enumerate() {
                            ui.selectable_value(&mut sel, idx, *label);
                        }
                    });
                if formats[sel] != draft.format {
                    draft.format = formats[sel];
                    draft.refresh_suggested_path(state);
                }
            });

            let row = setting_input_action_row(
                ui,
                "export_output",
                "Output File",
                &mut draft.output,
                "Choose a destination…",
                InputActionSizing::Fluid,
                "Choose File…",
                None,
                true,
            );
            if row.input.changed() {
                draft.output_edited = true;
            }
            semantics.record_response(
                "input-export-output",
                "textbox",
                "Output File",
                &row.input,
                false,
                None,
            );
            semantics.record_response(
                "btn-export-browse",
                "button",
                "Choose Export Destination",
                &row.action,
                false,
                None,
            );
            if row.action.clicked() {
                effects.browse_requested = true;
            }

            render_format_options(ui, draft);
        }
        ExportMode::Print => {
            if !cups_available {
                inline_notice_banner(
                    ui,
                    "CUPS client tools (lp/lpstat) were not found. Use Export File > PDF to save a PDF.",
                    InlineNoticeTone::Warning,
                );
                ui.add_space(4.0);
            } else {
                match destinations {
                    None => {
                        inline_notice_banner(
                            ui,
                            "Discovering CUPS printers…",
                            InlineNoticeTone::Info,
                        );
                        ui.add_space(4.0);
                    }
                    Some([]) => {
                        inline_notice_banner(
                            ui,
                            "No CUPS queues found. Install/enable CUPS or use Export File > PDF.",
                            InlineNoticeTone::Warning,
                        );
                        ui.add_space(4.0);
                    }
                    Some(dests) => {
                        setting_row(ui, "Printer", |ui, ctrl_w| {
                            let default_dest = dests.iter().find(|d| d.is_default);
                            let selected_label = draft
                                .printer
                                .as_ref()
                                .and_then(|name| dests.iter().find(|d| &d.name == name))
                                .or(default_dest)
                                .or_else(|| dests.first())
                                .map(|d| {
                                    if d.is_default {
                                        format!("{} (default)", d.name)
                                    } else {
                                        d.name.clone()
                                    }
                                })
                                .unwrap_or_else(|| "System default".to_owned());
                            egui::ComboBox::from_id_salt("export-printer-combo")
                                .selected_text(selected_label)
                                .width(ctrl_w)
                                .show_ui(ui, |ui| {
                                    for dest in dests {
                                        let label = if dest.is_default {
                                            format!("{} (default)", dest.name)
                                        } else if !dest.accepting {
                                            format!("{} — paused", dest.name)
                                        } else {
                                            dest.name.clone()
                                        };
                                        let selected = draft.printer.as_deref()
                                            == Some(dest.name.as_str())
                                            || (draft.printer.is_none() && dest.is_default);
                                        if ui
                                            .selectable_label(selected, label)
                                            .on_hover_text(dest.description.clone())
                                            .clicked()
                                        {
                                            draft.printer = Some(dest.name.clone());
                                        }
                                    }
                                });
                        });
                    }
                }
            }

            let mut keep = draft.keep_pdf;
            if setting_toggle_row(ui, "Also save generated PDF", &mut keep, "").changed() {
                draft.keep_pdf = keep;
            }
            if draft.keep_pdf {
                let row = setting_input_action_row(
                    ui,
                    "print_pdf_path",
                    "PDF Path",
                    &mut draft.print_pdf_path,
                    "Choose where to keep the PDF…",
                    InputActionSizing::Fluid,
                    "Choose File…",
                    None,
                    true,
                );
                if row.input.changed() {
                    draft.print_pdf_edited = true;
                }
                if row.action.clicked() {
                    effects.browse_requested = true;
                }
            }
        }
    }

    if draft.mode == ExportMode::Print || draft.format.is_pdf() {
        render_pdf_page_options(ui, draft);
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    section_heading(ui, "Content");
    let mut vw = draft.include_view_transform;
    if setting_toggle_row(ui, "Include rotation & flip", &mut vw, "").changed() {
        draft.include_view_transform = vw;
    }
    let mut ca = draft.include_color_adjust;
    if setting_toggle_row(ui, "Include Color & Light", &mut ca, "").changed() {
        draft.include_color_adjust = ca;
    }

    if !state.edit.stack.is_empty() {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!(
                "{} applied Quick Edit step(s) will be baked in",
                state.edit.stack.len()
            ))
            .small()
            .color(pal.text_muted),
        );
    }

    if let Some(result) = state.edit.last_export.as_ref() {
        ui.add_space(4.0);
        let summary = format!(
            "Last: {} · {} × {} · {}",
            result.path,
            result.width,
            result.height,
            format_bytes(result.bytes)
        );
        truncated_label(
            ui,
            egui::RichText::new(summary).small().color(pal.text_muted),
            ui.available_width(),
        );
    }

    effects
}

fn alpha_matte_row(ui: &mut Ui, draft: &mut ExportDialogDraft) {
    setting_row(ui, "Background", |ui, ctrl_w| {
        let mattes = ViewerAlphaMatte::ALL;
        let mut sel = mattes
            .iter()
            .position(|m| *m == draft.options.alpha_matte)
            .unwrap_or(0);
        egui::ComboBox::from_id_salt("export-alpha-matte-combo")
            .selected_text(mattes[sel].label())
            .width(ctrl_w)
            .show_ui(ui, |ui| {
                for (idx, matte) in mattes.iter().enumerate() {
                    ui.selectable_value(&mut sel, idx, matte.label());
                }
            });
        draft.options.alpha_matte = mattes[sel];
    });
}

fn render_format_options(ui: &mut Ui, draft: &mut ExportDialogDraft) {
    let pal = active_palette(ui.ctx());
    if draft.format.is_pdf() {
        return;
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    section_heading(ui, &format!("{} Options", draft.format.label()));
    match draft.format {
        ViewerExportFormat::Png => {
            setting_row(ui, "Compression", |ui, ctrl_w| {
                let levels = ViewerPngCompression::ALL;
                let mut sel = levels
                    .iter()
                    .position(|c| *c == draft.options.png_compression)
                    .unwrap_or(0);
                egui::ComboBox::from_id_salt("export-png-compression-combo")
                    .selected_text(levels[sel].label())
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        for (idx, level) in levels.iter().enumerate() {
                            ui.selectable_value(&mut sel, idx, level.label());
                        }
                    });
                draft.options.png_compression = levels[sel];
            });
            setting_row(ui, "Filter", |ui, ctrl_w| {
                let filters = ViewerPngFilter::ALL;
                let mut sel = filters
                    .iter()
                    .position(|f| *f == draft.options.png_filter)
                    .unwrap_or(0);
                egui::ComboBox::from_id_salt("export-png-filter-combo")
                    .selected_text(filters[sel].label())
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        for (idx, filter) in filters.iter().enumerate() {
                            ui.selectable_value(&mut sel, idx, filter.label());
                        }
                    });
                draft.options.png_filter = filters[sel];
            });
        }
        ViewerExportFormat::Jpeg => {
            let mut q = f32::from(draft.quality);
            let resp = comp_egui_kit::labeled_scrubber(
                ui,
                &mut q,
                &comp_egui_kit::ScrubberSpec {
                    id_salt: "export-quality",
                    label: "Quality",
                    min: 10.0,
                    max: 100.0,
                    default_value: 90.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "%",
                },
            );
            if resp.changed() {
                draft.quality = q.round().clamp(10.0, 100.0) as u8;
            }
            alpha_matte_row(ui, draft);
        }
        ViewerExportFormat::Webp => {
            ui.label(
                egui::RichText::new("Lossless VP8L encoding")
                    .small()
                    .color(pal.text_muted),
            );
        }
        ViewerExportFormat::Tiff => {
            setting_row(ui, "Compression", |ui, ctrl_w| {
                let algos = ViewerTiffCompression::ALL;
                let mut sel = algos
                    .iter()
                    .position(|c| *c == draft.options.tiff_compression)
                    .unwrap_or(0);
                egui::ComboBox::from_id_salt("export-tiff-compression-combo")
                    .selected_text(algos[sel].label())
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        for (idx, algo) in algos.iter().enumerate() {
                            ui.selectable_value(&mut sel, idx, algo.label());
                        }
                    });
                draft.options.tiff_compression = algos[sel];
            });
        }
        ViewerExportFormat::Ico => {
            setting_row(ui, "Max Size", |ui, ctrl_w| {
                const SIZES: [u16; 6] = [16, 32, 48, 64, 128, 256];
                let mut sel = SIZES
                    .iter()
                    .position(|s| *s == draft.options.ico_max_size)
                    .unwrap_or(5);
                egui::ComboBox::from_id_salt("export-ico-size-combo")
                    .selected_text(format!("{} px", SIZES[sel]))
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        for (idx, size) in SIZES.iter().enumerate() {
                            ui.selectable_value(&mut sel, idx, format!("{size} px"));
                        }
                    });
                draft.options.ico_max_size = SIZES[sel];
            });
        }
        ViewerExportFormat::Pnm => {
            let mut ascii = draft.options.pnm_ascii;
            if setting_toggle_row(
                ui,
                "ASCII text PPM (P3)",
                &mut ascii,
                "Writes plain-text P3 PPM instead of binary P6/PAM",
            )
            .changed()
            {
                draft.options.pnm_ascii = ascii;
                if ascii {
                    draft.options.include_alpha = false;
                }
            }
        }
        ViewerExportFormat::Hdr => {
            alpha_matte_row(ui, draft);
        }
        ViewerExportFormat::Gif => {
            ui.label(
                egui::RichText::new("256-color palette with 1-bit transparency")
                    .small()
                    .color(pal.text_muted),
            );
        }
        ViewerExportFormat::Farbfeld => {
            ui.label(
                egui::RichText::new("Lossless 16-bit RGBA")
                    .small()
                    .color(pal.text_muted),
            );
        }
        ViewerExportFormat::Bmp
        | ViewerExportFormat::Tga
        | ViewerExportFormat::Qoi
        | ViewerExportFormat::Exr
        | ViewerExportFormat::Pdf => {}
    }

    if draft.format.supports_optional_alpha()
        && !(draft.format == ViewerExportFormat::Pnm && draft.options.pnm_ascii)
    {
        let mut include_alpha = draft.options.include_alpha;
        if setting_toggle_row(ui, "Preserve alpha channel", &mut include_alpha, "").changed() {
            draft.options.include_alpha = include_alpha;
        }
        if !draft.options.include_alpha {
            alpha_matte_row(ui, draft);
        }
    }
}

fn render_pdf_page_options(ui: &mut Ui, draft: &mut ExportDialogDraft) {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    section_heading(ui, "PDF Page");
    setting_row(ui, "Paper", |ui, ctrl_w| {
        let papers = ViewerPdfPaper::ALL;
        let mut sel = papers.iter().position(|p| *p == draft.paper).unwrap_or(0);
        egui::ComboBox::from_id_salt("export-paper-combo")
            .selected_text(papers[sel].label())
            .width(ctrl_w)
            .show_ui(ui, |ui| {
                for (idx, paper) in papers.iter().enumerate() {
                    ui.selectable_value(&mut sel, idx, paper.label());
                }
            });
        draft.paper = papers[sel];
    });
    setting_row(ui, "Fit", |ui, ctrl_w| {
        let fits = ViewerPdfFit::ALL;
        let mut sel = fits.iter().position(|f| *f == draft.fit).unwrap_or(0);
        let labels: Vec<&str> = fits.iter().map(|f| f.label()).collect();
        egui::ComboBox::from_id_salt("export-fit-combo")
            .selected_text(labels[sel])
            .width(ctrl_w)
            .show_ui(ui, |ui| {
                for (idx, label) in labels.iter().enumerate() {
                    ui.selectable_value(&mut sel, idx, *label);
                }
            });
        draft.fit = fits[sel];
    });
    let mut margin = draft.margin_pt;
    let resp = comp_egui_kit::labeled_scrubber(
        ui,
        &mut margin,
        &comp_egui_kit::ScrubberSpec {
            id_salt: "export-pdf-margin",
            label: "Margin",
            min: 0.0,
            max: 72.0,
            default_value: 18.0,
            step: 1.0,
            decimals: 0,
            suffix: " pt",
        },
    );
    if resp.changed() {
        draft.margin_pt = margin;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::quick_edit_panel::CropDraft;
    use viewer_protocol::ViewerEditOp;

    fn state_with(path: &str) -> ViewerState {
        ViewerState {
            current_path: Some(path.to_owned()),
            ..ViewerState::default()
        }
    }

    #[test]
    fn suggested_output_sits_beside_the_source() {
        let draft = ExportDialogDraft::default();
        let state = state_with("/home/u/Pictures/cat.png");
        assert!(
            draft
                .build_command(&state, &QuickEditDraft::default(), None)
                .is_none()
        );
        let mut draft = ExportDialogDraft::default();
        draft.refresh_suggested_path(&state);
        assert_eq!(draft.output, "/home/u/Pictures/cat-edited.png");
        draft.format = ViewerExportFormat::Jpeg;
        draft.refresh_suggested_path(&state);
        assert_eq!(draft.output, "/home/u/Pictures/cat-edited.jpg");
        // A manual path is never overwritten.
        draft.output = "/tmp/mine.pdf".to_owned();
        draft.output_edited = true;
        draft.format = ViewerExportFormat::Pdf;
        draft.refresh_suggested_path(&state);
        assert_eq!(draft.output, "/tmp/mine.pdf");
    }

    #[test]
    fn export_command_carries_only_staged_ops() {
        // The committed stack is merged by `viewer-core`, so the dialog sends the staged ops only.
        let mut state = state_with("/tmp/a.png");
        state.edit.stack = vec![ViewerEditOp::Rotate { quarters: 1 }];
        let staged = QuickEditDraft {
            crop: CropDraft {
                enabled: true,
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 0.5,
                ..Default::default()
            },
            ..Default::default()
        };
        let draft = ExportDialogDraft {
            output: "/tmp/out.pdf".to_owned(),
            format: ViewerExportFormat::Pdf,
            ..Default::default()
        };
        let Some(ViewerCommand::ExportImage { request }) =
            draft.build_command(&state, &staged, None)
        else {
            panic!("expected an export command");
        };
        assert_eq!(request.path, "/tmp/out.pdf");
        assert_eq!(request.effective_format(), ViewerExportFormat::Pdf);
        assert_eq!(
            request.edits.ops,
            vec![ViewerEditOp::Crop {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 0.5,
            }]
        );
        assert!(request.edits.include_view_transform && request.edits.include_color_adjust);
    }

    #[test]
    fn print_command_selects_printer_and_optional_pdf() {
        let state = state_with("/tmp/b.png");
        let mut draft = ExportDialogDraft {
            mode: ExportMode::Print,
            printer: Some("Office".to_owned()),
            ..Default::default()
        };
        draft.print_pdf_path = "/tmp/keep.pdf".to_owned();
        draft.keep_pdf = true;
        let Some(ViewerCommand::PrintImage { request }) =
            draft.build_command(&state, &QuickEditDraft::default(), None)
        else {
            panic!("expected a print command");
        };
        assert_eq!(request.printer.as_deref(), Some("Office"));
        assert_eq!(request.pdf_path.as_deref(), Some("/tmp/keep.pdf"));

        draft.keep_pdf = false;
        draft.print_pdf_path.clear();
        let Some(ViewerCommand::PrintImage { request }) =
            draft.build_command(&state, &QuickEditDraft::default(), None)
        else {
            panic!("expected a print command");
        };
        assert!(request.pdf_path.is_none());
    }

    #[test]
    fn pdf_layout_is_sanitized() {
        let mut draft = ExportDialogDraft {
            paper: ViewerPdfPaper::Letter,
            fit: ViewerPdfFit::Stretch,
            margin_pt: f32::INFINITY,
            ..Default::default()
        };
        let layout = draft.layout();
        assert_eq!(layout.paper, ViewerPdfPaper::Letter);
        assert_eq!(layout.fit, ViewerPdfFit::Stretch);
        assert_eq!(layout.margin_pt, 18.0);
        draft.margin_pt = -5.0;
        assert_eq!(draft.layout().margin_pt, 0.0);
    }

    #[test]
    fn print_pdf_path_falls_back_to_the_source_stem() {
        assert_eq!(
            default_print_pdf_path("", Some("/tmp/photo.png")),
            "/tmp/photo.pdf"
        );
        assert_eq!(default_print_pdf_path("/tmp/x.pdf", None), "/tmp/x.pdf");
        assert_eq!(default_print_pdf_path("/tmp/x.png", None), "/tmp/x.pdf");
        assert_eq!(default_print_pdf_path("", None), "photon-print.pdf");
    }

    #[test]
    fn button_enabled_requires_a_path_or_destinations() {
        let mut draft = ExportDialogDraft::default();
        assert!(!out_body_can_confirm(&draft, None, true));
        draft.output = "/tmp/x.png".to_owned();
        assert!(out_body_can_confirm(&draft, None, true));
        draft.mode = ExportMode::Print;
        assert!(!out_body_can_confirm(&draft, None, true));
        assert!(!out_body_can_confirm(&draft, Some(&[]), true));
        let dest = ViewerPrintDestination {
            name: "Office".to_owned(),
            is_default: true,
            accepting: true,
            description: String::new(),
        };
        assert!(out_body_can_confirm(
            &draft,
            Some(std::slice::from_ref(&dest)),
            true
        ));
        // Without CUPS the Print path can never confirm.
        assert!(!out_body_can_confirm(&draft, Some(&[dest]), false));
    }
}
