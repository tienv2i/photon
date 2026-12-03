//! Quick Edit (rotate / flip / crop / resize) + Export + Print-to-PDF engine.
//!
//! Pure, GUI-free, and synchronous: every function takes the already-decoded full-resolution
//! RGBA8 buffer plus the descriptor structs from [`viewer_protocol::edit`], and returns either
//! encoded bytes or a written-file report. Keeping it synchronous means the same code path
//! serves the GUI (via `CoreHandle::dispatch`), headless one-shots, and journal replay.

use std::path::{Path, PathBuf};
use std::process::Command;

use comp_image::{
    ColorAdjustLut, ColorAdjustParams, EditResample, EditTransform, EncodeImageOptions, PdfPage,
    PdfPageLayout, PngCompression, PngFilter, TiffCompression, apply_edits,
    encode_image_rgba8_with_options, encode_rgba8_pdf,
};
use viewer_protocol::{
    ViewerColorAdjust, ViewerEditOp, ViewerEditRequest, ViewerEditState, ViewerExportFormat,
    ViewerExportJournalEntry, ViewerExportOptions, ViewerExportRequest, ViewerExportResult,
    ViewerPdfFit, ViewerPdfLayout, ViewerPngCompression, ViewerPngFilter, ViewerPrintDestination,
    ViewerPrintRequest, ViewerResample, ViewerTiffCompression,
};

/// Hard ceiling for a single exported image (`512 MiB` of RGBA8).
pub const MAX_EXPORT_PIXELS: u64 = 512 * 1024 * 1024 / 4;
/// Refuse to hand a PDF larger than this to `lp`.
pub const MAX_PRINT_PDF_BYTES: u64 = 256 * 1024 * 1024;

/// Full-resolution RGBA8 source for one playlist item.
#[derive(Debug, Clone)]
pub struct EditSource {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    /// Display-only rotation from `ViewerState::rotation_deg`.
    pub rotation_deg: i16,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl EditSource {
    pub fn new(width: u32, height: u32, rgba8: Vec<u8>) -> Self {
        Self {
            width,
            height,
            rgba8,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
        }
    }

    pub fn with_view_transform(mut self, rotation_deg: i16, flip_h: bool, flip_v: bool) -> Self {
        self.rotation_deg = rotation_deg;
        self.flip_h = flip_h;
        self.flip_v = flip_v;
        self
    }

    fn is_consistent(&self) -> bool {
        (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4))
            == Some(self.rgba8.len())
    }
}

/// Map the protocol resample kernel onto the L2 kernel.
pub const fn resample_to_l2(resample: ViewerResample) -> EditResample {
    match resample {
        ViewerResample::Nearest => EditResample::Nearest,
        ViewerResample::Bilinear => EditResample::Triangle,
        ViewerResample::Bicubic => EditResample::CatmullRom,
        ViewerResample::Gaussian => EditResample::Gaussian,
        ViewerResample::Lanczos => EditResample::Lanczos3,
    }
}

/// Map a protocol edit op onto the L2 transform.
pub fn edit_op_to_l2(op: &ViewerEditOp) -> EditTransform {
    match *op {
        ViewerEditOp::Rotate { quarters } => EditTransform::Rotate { quarters },
        ViewerEditOp::FlipHorizontal => EditTransform::FlipHorizontal,
        ViewerEditOp::FlipVertical => EditTransform::FlipVertical,
        ViewerEditOp::Crop {
            x,
            y,
            width,
            height,
        } => EditTransform::Crop {
            x,
            y,
            width,
            height,
        },
        ViewerEditOp::Resize {
            width,
            height,
            resample,
            pad_rgba: Some(fill_rgba),
        } => EditTransform::ResizePad {
            width,
            height,
            resample: resample_to_l2(resample),
            fill_rgba,
        },
        ViewerEditOp::Resize {
            width,
            height,
            resample,
            pad_rgba: None,
        } => EditTransform::Resize {
            width,
            height,
            resample: resample_to_l2(resample),
        },
    }
}

/// Size of the source after applying `ops` (and optionally the view transform), without
/// touching pixels. Used by the panel to show `W × H → W' × H'`.
pub fn predicted_size(source: &EditSource, ops: &[ViewerEditOp], include_view: bool) -> [u32; 2] {
    let mut width = source.width.max(1);
    let mut height = source.height.max(1);
    let mut apply = |op: &ViewerEditOp| {
        let Some(op) = op.sanitized() else {
            return;
        };
        match op {
            ViewerEditOp::Rotate { quarters } => {
                // 180° keeps the dimensions; 90°/270° transpose them.
                if quarters % 2 == 1 {
                    std::mem::swap(&mut width, &mut height);
                }
            }
            ViewerEditOp::Crop {
                width: cw,
                height: ch,
                ..
            } => {
                width = ((cw * width as f32).round() as u32).max(1);
                height = ((ch * height as f32).round() as u32).max(1);
            }
            ViewerEditOp::Resize {
                width: rw,
                height: rh,
                ..
            } => {
                width = rw.max(1);
                height = rh.max(1);
            }
            ViewerEditOp::FlipHorizontal | ViewerEditOp::FlipVertical => {}
        }
    };
    for op in ops {
        apply(op);
    }
    if include_view && source.rotation_deg.rem_euclid(180) == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    [width, height]
}

/// Apply the view transform and the edit stack to `source`, returning straight RGBA8.
pub fn render_edited(
    source: &EditSource,
    request: &ViewerEditRequest,
    color: Option<&ColorAdjustParams>,
) -> Result<(u32, u32, Vec<u8>), String> {
    if !source.is_consistent() {
        return Err(format!(
            "source buffer is {} bytes but {}x{} needs {}",
            source.rgba8.len(),
            source.width,
            source.height,
            u64::from(source.width) * u64::from(source.height) * 4,
        ));
    }
    let pixels_needed = (source.width as u64) * (source.height as u64);
    if pixels_needed > MAX_EXPORT_PIXELS {
        return Err(format!(
            "{pixels_needed} pixels exceeds the {MAX_EXPORT_PIXELS} pixel export cap"
        ));
    }

    let mut ops: Vec<ViewerEditOp> = Vec::with_capacity(request.ops.len() + 3);
    if request.include_view_transform {
        ops.extend(viewer_protocol::view_transform_ops(
            source.rotation_deg,
            source.flip_h,
            source.flip_v,
        ));
    }
    ops.extend(request.ops.iter().filter_map(ViewerEditOp::sanitized));
    let l2_ops: Vec<EditTransform> = ops.iter().map(edit_op_to_l2).collect();
    let edited = apply_edits(source.width, source.height, &source.rgba8, &l2_ops)?;
    let (width, height, mut rgba8) = (edited.width, edited.height, edited.rgba8);

    if request.include_color_adjust
        && let Some(params) = color
        && !params.is_identity()
    {
        ColorAdjustLut::from_params(params).apply_rgba8_in_place(&mut rgba8);
    }
    Ok((width, height, rgba8))
}

/// Convert the protocol DTO into the L2 adjustment params.
///
/// `viewer-protocol` deliberately mirrors the struct instead of depending on `comp-image`, so this
/// is the single place the two representations meet.
pub fn color_params_of(dto: &ViewerColorAdjust) -> ColorAdjustParams {
    ColorAdjustParams {
        exposure: dto.exposure,
        brightness: dto.brightness,
        contrast: dto.contrast,
        highlights: dto.highlights,
        shadows: dto.shadows,
        saturation: dto.saturation,
        warmth: dto.warmth,
        tint: dto.tint,
    }
}

/// Color params an export/print request should bake in (`None` = no LUT pass at all).
///
/// The request carries the session's Color & Light values, so the caller decides what "matched the
/// screen" means; identity params collapse to `None` to skip the LUT pass entirely.
pub fn requested_color(edit: &ViewerEditRequest) -> Option<ColorAdjustParams> {
    if !edit.include_color_adjust {
        return None;
    }
    let params = edit.color.as_ref().map(color_params_of)?;
    (!params.is_identity()).then_some(params)
}

/// The DTO a caller should attach so an export records the color it baked in.
pub fn color_dto(params: Option<&ColorAdjustParams>) -> Option<ViewerColorAdjust> {
    params.map(|p| ViewerColorAdjust {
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

/// Map the protocol PDF layout onto the L2 page layout.
pub fn pdf_layout_of(layout: &ViewerPdfLayout) -> PdfPageLayout {
    let (page_width_pt, page_height_pt) = layout.paper.points();
    let base = PdfPageLayout {
        page_width_pt,
        page_height_pt,
        margin_pt: layout.margin_pt,
        preserve_aspect: !matches!(layout.fit, ViewerPdfFit::Stretch),
    };
    // `Cover` needs the image to overflow the printable box; the L2 writer always centers and
    // clips to the MediaBox, so the aspect-preserving branch plus a 0 margin is the closest
    // lossless mapping. Contain stays the safe default.
    match layout.fit {
        ViewerPdfFit::Contain | ViewerPdfFit::Stretch => base,
        ViewerPdfFit::Cover => PdfPageLayout {
            margin_pt: 0.0,
            ..base
        },
    }
}

fn codec_options_of(quality: u8, options: &ViewerExportOptions) -> EncodeImageOptions {
    let options = options.sanitized();
    EncodeImageOptions {
        jpeg_quality: quality.clamp(10, 100),
        alpha_matte: options.alpha_matte.rgb(),
        png_compression: match options.png_compression {
            ViewerPngCompression::Default => PngCompression::Default,
            ViewerPngCompression::Fast => PngCompression::Fast,
            ViewerPngCompression::Best => PngCompression::Best,
            ViewerPngCompression::Uncompressed => PngCompression::Uncompressed,
        },
        png_filter: match options.png_filter {
            ViewerPngFilter::Adaptive => PngFilter::Adaptive,
            ViewerPngFilter::Paeth => PngFilter::Paeth,
            ViewerPngFilter::Sub => PngFilter::Sub,
            ViewerPngFilter::Up => PngFilter::Up,
            ViewerPngFilter::Avg => PngFilter::Avg,
            ViewerPngFilter::NoFilter => PngFilter::NoFilter,
        },
        tiff_compression: match options.tiff_compression {
            ViewerTiffCompression::Uncompressed => TiffCompression::Uncompressed,
            ViewerTiffCompression::Lzw => TiffCompression::Lzw,
            ViewerTiffCompression::Deflate => TiffCompression::Deflate,
            ViewerTiffCompression::Packbits => TiffCompression::Packbits,
        },
        include_alpha: options.include_alpha,
        pnm_ascii: options.pnm_ascii,
        ico_max_size: options.ico_max_size,
    }
}

/// Encode already-rendered pixels into the requested container format.
pub fn encode_export(
    width: u32,
    height: u32,
    rgba8: &[u8],
    format: ViewerExportFormat,
    quality: u8,
    options: &ViewerExportOptions,
    layout: &ViewerPdfLayout,
) -> Result<Vec<u8>, String> {
    if format.is_pdf() {
        let pdf_layout = pdf_layout_of(layout);
        return encode_rgba8_pdf(
            &[PdfPage {
                width,
                height,
                rgba8,
            }],
            pdf_layout,
            Some("Photon Viewer export"),
        );
    }
    let codec_opts = codec_options_of(quality, options);
    encode_image_rgba8_with_options(rgba8, width, height, format.extension(), &codec_opts)
        .map_err(|e| e.to_string())
}

/// Write `bytes` to `path` atomically (`<path>.tmp` + rename) and return the byte count.
pub fn write_export_file(path: &Path, bytes: &[u8]) -> Result<u64, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let tmp = tmp_path_for(path);
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })?;
    Ok(bytes.len() as u64)
}

fn tmp_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "export.tmp".into());
    name.push(".tmp");
    path.with_file_name(name)
}

/// Export one image (edits applied) to a container file.
pub fn export_image(
    source: &EditSource,
    request: &ViewerExportRequest,
    color: Option<&ColorAdjustParams>,
) -> Result<ViewerExportResult, String> {
    let request = request.sanitized();
    if request.path.trim().is_empty() {
        return Err("export path is empty".to_owned());
    }
    let path = PathBuf::from(&request.path);
    let (width, height, rgba8) = render_edited(source, &request.edits, color)?;
    let format = request.effective_format();
    let bytes = encode_export(
        width,
        height,
        &rgba8,
        format,
        request.quality,
        &request.options,
        &request.layout,
    )?;
    let written = write_export_file(&path, &bytes)?;
    let edit_ops = request
        .edits
        .ops
        .iter()
        .filter_map(ViewerEditOp::sanitized)
        .map(|op| op.slug())
        .collect::<Vec<_>>();
    Ok(ViewerExportResult {
        path: request.path.clone(),
        format,
        width,
        height,
        bytes: written,
        pages: 1,
        checksum: ViewerExportResult::checksum_for(format, width, height, &edit_ops),
        edit_ops,
    })
}

/// Backup `path` to `<path>.bak` (only when `.bak` does not already exist so the true original is
/// preserved across multiple saves) and overwrite `path` atomically with the edited pixels.
pub fn save_edited_in_place(
    source: &EditSource,
    path: &Path,
    ops: &[ViewerEditOp],
    color: Option<&ColorAdjustParams>,
) -> Result<(u32, u32), String> {
    let format = ViewerExportFormat::try_from_raster_path(path)
        .ok_or_else(|| "in-place save is only supported for raster export formats".to_owned())?;
    let include_color = color.is_some_and(|p| !p.is_identity());
    let request = ViewerEditRequest {
        ops: ops.to_vec(),
        include_view_transform: true,
        include_color_adjust: include_color,
        color: color_dto(color.filter(|p| !p.is_identity())),
    };
    let (width, height, rgba8) = render_edited(source, &request, color)?;
    let bytes = encode_export(
        width,
        height,
        &rgba8,
        format,
        94,
        &ViewerExportOptions::default(),
        &ViewerPdfLayout::default(),
    )?;

    let mut bak_os = path.as_os_str().to_os_string();
    bak_os.push(".bak");
    let bak_path = PathBuf::from(bak_os);
    if !bak_path.exists() {
        std::fs::copy(path, &bak_path).map_err(|e| format!("failed to backup original: {e}"))?;
    }
    write_export_file(path, &bytes)?;
    Ok((width, height))
}

/// Export several playlist items into a single multi-page PDF.
pub fn export_pdf_pages(
    pages: &[(EditSource, ViewerEditRequest)],
    path: &Path,
    layout: &ViewerPdfLayout,
    color: Option<&ColorAdjustParams>,
) -> Result<ViewerExportResult, String> {
    if pages.is_empty() {
        return Err("nothing to export".to_owned());
    }
    let mut rendered: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(pages.len());
    for (source, edits) in pages {
        let mut edits = edits.clone();
        edits.include_view_transform = true;
        rendered.push(render_edited(source, &edits, color)?);
    }
    let pdf_pages: Vec<PdfPage<'_>> = rendered
        .iter()
        .map(|(width, height, rgba8)| PdfPage {
            width: *width,
            height: *height,
            rgba8,
        })
        .collect();
    let bytes = encode_rgba8_pdf(
        &pdf_pages,
        pdf_layout_of(layout),
        Some(
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Photon Viewer export"),
        ),
    )?;
    let written = write_export_file(path, &bytes)?;
    let (width, height) = rendered.first().map(|(w, h, _)| (*w, *h)).unwrap_or((0, 0));
    Ok(ViewerExportResult {
        path: path.to_string_lossy().into_owned(),
        format: ViewerExportFormat::Pdf,
        width,
        height,
        bytes: written,
        pages: rendered.len() as u32,
        edit_ops: Vec::new(),
        checksum: ViewerExportResult::checksum_for(
            ViewerExportFormat::Pdf,
            width,
            height,
            &[format!("pages:{}", rendered.len())],
        ),
    })
}

/// Initial [`ViewerEditState`] for a freshly opened image.
pub fn reset_edit_state(source_size: Option<[u32; 2]>) -> ViewerEditState {
    ViewerEditState {
        stack: Vec::new(),
        redo: Vec::new(),
        preview_size: source_size,
        revision: 0,
        last_export: None,
    }
}

/// Recompute `preview_size` after a stack mutation.
pub fn refresh_edit_state(state: &mut ViewerEditState, source: &EditSource) {
    state.preview_size = Some(predicted_size(source, &state.stack, true));
    state.revision = state.revision.wrapping_add(1);
}

/// Journal entry for an export/print job (descriptor only, no paths beyond the basename).
pub fn journal_entry_for_export(
    result: &ViewerExportResult,
    printer: Option<&str>,
    color: Option<&ColorAdjustParams>,
) -> ViewerExportJournalEntry {
    ViewerExportJournalEntry {
        kind: if printer.is_some() { "print" } else { "export" }.to_owned(),
        format: result.format.label().to_ascii_lowercase(),
        width: result.width,
        height: result.height,
        pages: result.pages,
        edit_ops: result.edit_ops.clone(),
        output_name: ViewerExportJournalEntry::output_name_of(Path::new(&result.path)),
        printer: printer.map(str::to_owned),
        color: color_dto(color),
    }
}

// ---------------------------------------------------------------------------
// CUPS printing
// ---------------------------------------------------------------------------

/// Parse `lpstat -a` + `lpstat -d` output into destinations.
///
/// `lpstat -a` lines look like `Brother_HL_L2350DW accepting requests since Mon 01 Jan ...`.
pub fn parse_lpstat_output(accepting: &str, default_line: &str) -> Vec<ViewerPrintDestination> {
    let default = default_line
        .trim()
        .strip_prefix("system default destination:")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let mut out: Vec<ViewerPrintDestination> = Vec::new();
    for line in accepting.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, rest)) = line.split_once(' ') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let lowered = rest.to_ascii_lowercase();
        let accepts = lowered.starts_with("accepting");
        let description = rest
            .strip_prefix("accepting requests since ")
            .or_else(|| rest.strip_prefix("not accepting requests since "))
            .unwrap_or(rest)
            .trim()
            .to_owned();
        out.push(ViewerPrintDestination {
            name: name.to_owned(),
            description,
            is_default: default.as_deref() == Some(name),
            accepting: accepts,
        });
    }
    out.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Shell out to CUPS to list destinations. Returns an empty list when CUPS is unavailable.
#[cfg(unix)]
pub fn discover_print_destinations() -> Vec<ViewerPrintDestination> {
    let run = |args: &[&str]| -> String {
        Command::new("lpstat")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    parse_lpstat_output(&run(&["-a"]), &run(&["-d"]))
}

#[cfg(not(unix))]
pub fn discover_print_destinations() -> Vec<ViewerPrintDestination> {
    Vec::new()
}

/// Command line used to submit a PDF to a queue.
pub fn lp_arguments(pdf: &Path, printer: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = Vec::with_capacity(3);
    if let Some(printer) = printer.map(str::trim).filter(|p| !p.is_empty()) {
        args.push("-d".to_owned());
        args.push(printer.to_owned());
    }
    args.push(pdf.to_string_lossy().into_owned());
    args
}

/// Submit an existing PDF to CUPS via `lp`.
#[cfg(unix)]
pub fn submit_to_printer(pdf: &Path, printer: Option<&str>) -> Result<String, String> {
    let bytes = std::fs::metadata(pdf)
        .map_err(|e| format!("cannot stat {}: {e}", pdf.display()))?
        .len();
    if bytes == 0 {
        return Err("refusing to print an empty PDF".to_owned());
    }
    if bytes > MAX_PRINT_PDF_BYTES {
        return Err(format!(
            "PDF is {bytes} bytes, above the {MAX_PRINT_PDF_BYTES} byte print cap"
        ));
    }
    let output = Command::new("lp")
        .args(lp_arguments(pdf, printer))
        .output()
        .map_err(|e| format!("cannot run `lp` (is CUPS installed?): {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("`lp` failed with {}", output.status)
        } else {
            stderr
        });
    }
    Ok(stdout)
}

#[cfg(not(unix))]
pub fn submit_to_printer(_pdf: &Path, _printer: Option<&str>) -> Result<String, String> {
    Err("printing is only wired up on Unix/CUPS builds".to_owned())
}

/// Render one image to PDF and submit it, keeping or deleting the intermediate PDF.
pub fn print_image(
    source: &EditSource,
    request: &ViewerPrintRequest,
    color: Option<&ColorAdjustParams>,
    scratch_dir: &Path,
) -> Result<(ViewerExportResult, Option<String>), String> {
    let request = request.sanitized();
    let (width, height, rgba8) = render_edited(source, &request.edits, color)?;
    let keep_path = request.pdf_path.as_deref().map(PathBuf::from);
    let pdf_path = match &keep_path {
        Some(path) => path.clone(),
        None => {
            std::fs::create_dir_all(scratch_dir).map_err(|e| {
                format!(
                    "cannot create print scratch dir {}: {e}",
                    scratch_dir.display()
                )
            })?;
            scratch_dir.join(format!(
                "photon-print-{}-{width}x{height}.pdf",
                std::process::id()
            ))
        }
    };
    let pdf = encode_rgba8_pdf(
        &[PdfPage {
            width,
            height,
            rgba8: &rgba8,
        }],
        pdf_layout_of(&request.layout),
        Some("Photon Viewer print"),
    )?;
    let written = write_export_file(&pdf_path, &pdf)?;
    let job = submit_to_printer(&pdf_path, request.printer.as_deref())?;
    let keep = keep_path.is_some();
    if !keep {
        let _ = std::fs::remove_file(&pdf_path);
    }
    let edit_ops = request
        .edits
        .ops
        .iter()
        .filter_map(ViewerEditOp::sanitized)
        .map(|op| op.slug())
        .collect::<Vec<_>>();
    Ok((
        ViewerExportResult {
            path: if keep {
                pdf_path.to_string_lossy().into_owned()
            } else {
                job.clone()
            },
            format: ViewerExportFormat::Pdf,
            width,
            height,
            bytes: written,
            pages: 1,
            checksum: ViewerExportResult::checksum_for(
                ViewerExportFormat::Pdf,
                width,
                height,
                &edit_ops,
            ),
            edit_ops,
        },
        keep.then(|| pdf_path.to_string_lossy().into_owned()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_protocol::ViewerEditOp;

    fn source(w: u32, h: u32) -> EditSource {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 8) as u8, (y * 8) as u8, 32, 255]);
            }
        }
        EditSource::new(w, h, rgba)
    }

    #[test]
    fn predicted_size_matches_render_after_full_stack() {
        let src = source(40, 20);
        let request = ViewerEditRequest {
            ops: vec![
                ViewerEditOp::Rotate { quarters: 1 },
                ViewerEditOp::Crop {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 0.5,
                },
                ViewerEditOp::Resize {
                    width: 64,
                    height: 48,
                    resample: ViewerResample::Bilinear,
                    pad_rgba: None,
                },
            ],
            include_view_transform: false,
            include_color_adjust: false,
            color: None,
        };
        let predicted = predicted_size(&src, &request.ops, false);
        let (w, h, rgba) = render_edited(&src, &request, None).unwrap();
        assert_eq!(predicted, [w, h]);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
    }

    #[test]
    fn view_transform_is_baked_in_when_requested() {
        let src = source(10, 6).with_view_transform(90, false, false);
        let request = ViewerEditRequest {
            ops: Vec::new(),
            include_view_transform: true,
            include_color_adjust: false,
            color: None,
        };
        let (w, h, _) = render_edited(&src, &request, None).unwrap();
        assert_eq!((w, h), (6, 10));

        let request = ViewerEditRequest {
            include_view_transform: false,
            ..request
        };
        let (w, h, _) = render_edited(&src, &request, None).unwrap();
        assert_eq!((w, h), (10, 6));
    }

    #[test]
    fn export_writes_png_jpeg_and_pdf_atomically() {
        let tmp = std::env::temp_dir().join(format!("photon-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let src = source(24, 12);

        let png_path = tmp.join("out.png");
        let result = export_image(
            &src,
            &ViewerExportRequest {
                path: png_path.to_string_lossy().into_owned(),
                format: ViewerExportFormat::Png,
                quality: 90,
                options: ViewerExportOptions::default(),
                layout: ViewerPdfLayout::default(),
                edits: ViewerEditRequest::default(),
            },
            None,
        )
        .unwrap();
        assert_eq!(result.format, ViewerExportFormat::Png);
        assert_eq!((result.width, result.height), (24, 12));
        assert!(result.bytes > 0);
        assert!(png_path.is_file());
        assert!(!tmp.join("out.png.tmp").exists());

        let pdf_path = tmp.join("out.pdf");
        export_image(
            &src,
            &ViewerExportRequest {
                path: pdf_path.to_string_lossy().into_owned(),
                format: ViewerExportFormat::Png, // extension wins
                quality: 90,
                options: ViewerExportOptions::default(),
                layout: ViewerPdfLayout::default(),
                edits: ViewerEditRequest::default(),
            },
            None,
        )
        .unwrap();
        let pdf = std::fs::read(&pdf_path).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"));

        let result = export_image(
            &src,
            &ViewerExportRequest {
                path: tmp.join("out.jpg").to_string_lossy().into_owned(),
                format: ViewerExportFormat::Jpeg,
                quality: 90,
                options: ViewerExportOptions::default(),
                layout: ViewerPdfLayout::default(),
                edits: ViewerEditRequest::default(),
            },
            None,
        )
        .unwrap();
        assert_eq!(result.format, ViewerExportFormat::Jpeg);

        let entry = journal_entry_for_export(&result, None, None);
        assert_eq!(entry.kind, "export");
        assert_eq!(entry.output_name, "out.jpg");
        assert!(entry.checksum().starts_with("fnv1a64:"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn multi_page_pdf_export_reports_page_count() {
        let tmp = std::env::temp_dir().join(format!("photon-export-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let pages = vec![
            (source(20, 10), ViewerEditRequest::default()),
            (source(10, 20), ViewerEditRequest::default()),
        ];
        let path = tmp.join("book.pdf");
        let result = export_pdf_pages(&pages, &path, &ViewerPdfLayout::default(), None).unwrap();
        assert_eq!(result.pages, 2);
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Count 2"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lpstat_output_parses_default_and_accepting_flags() {
        let accepting = "Brother_HL_L2350DW accepting requests since Mon 01 Jan 2026\n\
                         Office not accepting requests since Tue 02 Jan 2026\n";
        let default = "system default destination: Brother_HL_L2350DW\n";
        let dests = parse_lpstat_output(accepting, default);
        assert_eq!(dests.len(), 2);
        assert_eq!(dests[0].name, "Brother_HL_L2350DW");
        assert!(dests[0].is_default && dests[0].accepting);
        assert_eq!(dests[0].description, "Mon 01 Jan 2026");
        assert_eq!(dests[1].name, "Office");
        assert!(!dests[1].is_default && !dests[1].accepting);
        assert!(parse_lpstat_output("", "").is_empty());
    }

    #[test]
    fn lp_arguments_include_destination_only_when_set() {
        let pdf = Path::new("/tmp/x.pdf");
        assert_eq!(
            lp_arguments(pdf, Some("Office")),
            vec![
                "-d".to_owned(),
                "Office".to_owned(),
                "/tmp/x.pdf".to_owned()
            ]
        );
        assert_eq!(lp_arguments(pdf, None), vec!["/tmp/x.pdf".to_owned()]);
        assert_eq!(lp_arguments(pdf, Some("  ")), vec!["/tmp/x.pdf".to_owned()]);
    }

    #[test]
    fn export_rejects_buffer_mismatch_and_empty_path() {
        let mut src = source(4, 4);
        src.width = 8;
        assert!(render_edited(&src, &ViewerEditRequest::default(), None).is_err());
        let src = source(4, 4);
        assert!(
            export_image(
                &src,
                &ViewerExportRequest {
                    path: "   ".to_owned(),
                    format: ViewerExportFormat::Png,
                    quality: 90,
                    options: ViewerExportOptions::default(),
                    layout: ViewerPdfLayout::default(),
                    edits: ViewerEditRequest::default(),
                },
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn save_edited_in_place_creates_bak_and_bakes_color_adjust() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("photon-save-color-test-{nanos}"));
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("photo.png");

        let src = EditSource::new(2, 2, [100, 100, 100, 255].repeat(4));
        let orig_bytes = encode_export(
            2,
            2,
            &src.rgba8,
            ViewerExportFormat::Png,
            90,
            &ViewerExportOptions::default(),
            &ViewerPdfLayout::default(),
        )
        .unwrap();
        std::fs::write(&path, &orig_bytes).unwrap();

        let color = ColorAdjustParams {
            brightness: 40.0,
            ..Default::default()
        };
        let (w, h) = save_edited_in_place(&src, &path, &[], Some(&color)).unwrap();
        assert_eq!((w, h), (2, 2));

        let bak = tmp.join("photo.png.bak");
        assert!(bak.is_file());
        assert_eq!(std::fs::read(&bak).unwrap(), orig_bytes);

        let updated =
            comp_image::decode_rgba8(&path, &comp_image::DecodeLimits::default()).unwrap();
        assert!(
            updated.rgba8[0] > 100,
            "expected brightened pixel, got {}",
            updated.rgba8[0]
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
