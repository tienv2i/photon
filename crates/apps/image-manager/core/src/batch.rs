//! Non-blocking batch image processing engine for `photon-image-manager` (`0%` GUI).
//!
//! Powered by L2 `comp-image` primitives:
//! - Format eligibility filtering (`classify_batch_path`) so incompatible formats (folders,
//!   containers, SVG/PSD/RAW/HEIC/AVIF/JXL, animated GIF/WebP) are safely skipped with reasons.
//! - Separated actions: `Rotate`, `Flip`, `Resize` (Fit / Fill & Pad + color / Stretch), and
//!   `Crop` (`X/Y` and 9-point `Anchor`, in `px` or `%`).
//! - Atomic writes with `.bak` backup (Overwrite), non-overwriting sibling files (Save Alongside),
//!   or destination folder (Output Folder).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use comp_image::{
    CropAnchor, DecodeBudget, DecodeLimits, EditResample, EditTransform, EncodeImageOptions,
    WritableRasterFormat, apply_edits, crop_rgba8_anchor_buffer, crop_rgba8_pixels_buffer,
    decode_image_with_budget, detect_writable_raster_format, encode_image_rgba8_with_options,
    is_animated_webp_file, resize_rgba8_buffer, resize_rgba8_fit_buffer, resize_rgba8_pad_buffer,
};
use comp_open::VirtualEntryRef;
use manager_protocol::{
    BatchActionKind, BatchCropAnchor, BatchCropCoordMode, BatchCropUnit, BatchFlipAxis,
    BatchItemOutcome, BatchItemStatus, BatchJobStatus, BatchJobSummary, BatchOutputMode,
    BatchOutputOptions, BatchResample, BatchResizeMode, BatchRotateAngle,
};

#[derive(Debug, Clone)]
pub enum BatchSpec {
    Rotate {
        angle: BatchRotateAngle,
    },
    Flip {
        axis: BatchFlipAxis,
    },
    Resize {
        mode: BatchResizeMode,
        width: u32,
        height: u32,
        resample: BatchResample,
        pad_color_rgba: [u8; 4],
    },
    Crop {
        coord_mode: BatchCropCoordMode,
        unit: BatchCropUnit,
        x: u32,
        y: u32,
        anchor: BatchCropAnchor,
        width: u32,
        height: u32,
    },
}

impl BatchSpec {
    pub const fn kind(&self) -> BatchActionKind {
        match self {
            Self::Rotate { .. } => BatchActionKind::Rotate,
            Self::Flip { .. } => BatchActionKind::Flip,
            Self::Resize { .. } => BatchActionKind::Resize,
            Self::Crop { .. } => BatchActionKind::Crop,
        }
    }
}

/// Check whether `path` is eligible for raster pixel batch operations.
pub fn classify_batch_path(path: &Path) -> Result<WritableRasterFormat, String> {
    if VirtualEntryRef::parse(path).is_some() {
        return Err("container entry cannot be batch-edited".to_owned());
    }
    if path.is_dir() {
        return Err("directory skipped".to_owned());
    }
    if !path.is_file() {
        return Err("file does not exist".to_owned());
    }
    let fmt = detect_writable_raster_format(path)
        .ok_or_else(|| "unsupported format for pixel batch".to_owned())?;
    if fmt == WritableRasterFormat::Webp && is_animated_webp_file(path) {
        return Err("animated WebP skipped to preserve frames".to_owned());
    }
    Ok(fmt)
}

fn map_resample(r: BatchResample) -> EditResample {
    match r {
        BatchResample::Nearest => EditResample::Nearest,
        BatchResample::Bilinear => EditResample::Triangle,
        BatchResample::Bicubic => EditResample::CatmullRom,
        BatchResample::Gaussian => EditResample::Gaussian,
        BatchResample::Lanczos => EditResample::Lanczos3,
    }
}

fn map_anchor(a: BatchCropAnchor) -> CropAnchor {
    match a {
        BatchCropAnchor::TopLeft => CropAnchor::TopLeft,
        BatchCropAnchor::TopCenter => CropAnchor::TopCenter,
        BatchCropAnchor::TopRight => CropAnchor::TopRight,
        BatchCropAnchor::MiddleLeft => CropAnchor::MiddleLeft,
        BatchCropAnchor::Center => CropAnchor::Center,
        BatchCropAnchor::MiddleRight => CropAnchor::MiddleRight,
        BatchCropAnchor::BottomLeft => CropAnchor::BottomLeft,
        BatchCropAnchor::BottomCenter => CropAnchor::BottomCenter,
        BatchCropAnchor::BottomRight => CropAnchor::BottomRight,
    }
}

fn unique_dest_path(dir: &Path, stem: &str, suffix: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}{suffix}.{ext}"));
    if !first.exists() {
        return first;
    }
    for idx in 1u32..10_000 {
        let candidate = dir.join(format!("{stem}{suffix}_{idx}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}{suffix}_out.{ext}"))
}

fn write_bytes_atomically_in_dir(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("destination has no parent dir: {}", dest.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("batch.out");
    let tmp = parent.join(format!(".{name}.photon-batch-{}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to replace {}: {e}", dest.display()));
    }
    Ok(())
}

fn process_single_file(
    src: &Path,
    fmt: WritableRasterFormat,
    spec: &BatchSpec,
    output: &BatchOutputOptions,
) -> Result<PathBuf, String> {
    let budget = DecodeBudget {
        limits: DecodeLimits::default(),
        ram_budget_bytes: 512 * 1024 * 1024,
        single_tex_max_edge: 32_768,
        single_tex_max_bytes: 512 * 1024 * 1024,
        overview_max_edge: 32_768,
    };
    let decoded =
        decode_image_with_budget(src, &budget, true).map_err(|e| format!("decode failed: {e}"))?;

    let (src_w, src_h, rgba8): (u32, u32, &[u8]) =
        if let Some(full) = decoded.pyramid.as_deref().and_then(|levels| levels.first()) {
            (full.width.max(1), full.height.max(1), full.rgba8.as_slice())
        } else {
            (
                decoded.width.max(1),
                decoded.height.max(1),
                decoded.rgba8.as_slice(),
            )
        };

    let (out_w, out_h, out_rgba) = match *spec {
        BatchSpec::Rotate { angle } => {
            let res = apply_edits(
                src_w,
                src_h,
                rgba8,
                &[EditTransform::Rotate {
                    quarters: angle.quarters_cw(),
                }],
            )?;
            (res.width, res.height, res.rgba8)
        }
        BatchSpec::Flip { axis } => {
            let ops = match axis {
                BatchFlipAxis::Horizontal => vec![EditTransform::FlipHorizontal],
                BatchFlipAxis::Vertical => vec![EditTransform::FlipVertical],
                BatchFlipAxis::Both => {
                    vec![EditTransform::FlipHorizontal, EditTransform::FlipVertical]
                }
            };
            let res = apply_edits(src_w, src_h, rgba8, &ops)?;
            (res.width, res.height, res.rgba8)
        }
        BatchSpec::Resize {
            mode,
            width,
            height,
            resample,
            pad_color_rgba,
        } => {
            let r = map_resample(resample);
            match mode {
                BatchResizeMode::FitKeepAspect => {
                    let res = resize_rgba8_fit_buffer(rgba8, src_w, src_h, width, height, r)?;
                    (res.width, res.height, res.rgba8)
                }
                BatchResizeMode::PadKeepAspect => {
                    let effective_fill = if !fmt.supports_alpha() && pad_color_rgba[3] == 0 {
                        [255, 255, 255, 255]
                    } else {
                        pad_color_rgba
                    };
                    let res = resize_rgba8_pad_buffer(
                        rgba8,
                        src_w,
                        src_h,
                        width,
                        height,
                        r,
                        effective_fill,
                    )?;
                    (res.width, res.height, res.rgba8)
                }
                BatchResizeMode::StretchExact => {
                    resize_rgba8_buffer(rgba8, src_w, src_h, width, height, r)?
                }
            }
        }
        BatchSpec::Crop {
            coord_mode,
            unit,
            x,
            y,
            anchor,
            width,
            height,
        } => {
            let (px_w, px_h) = match unit {
                BatchCropUnit::Pixels => (width, height),
                BatchCropUnit::Percent => (
                    ((src_w as f64 * (width.min(100) as f64) / 100.0).round() as u32).max(1),
                    ((src_h as f64 * (height.min(100) as f64) / 100.0).round() as u32).max(1),
                ),
            };
            match coord_mode {
                BatchCropCoordMode::Xy => {
                    let (px_x, px_y) = match unit {
                        BatchCropUnit::Pixels => (x, y),
                        BatchCropUnit::Percent => (
                            ((src_w as f64 * (x.min(100) as f64) / 100.0).floor() as u32)
                                .min(src_w.saturating_sub(1)),
                            ((src_h as f64 * (y.min(100) as f64) / 100.0).floor() as u32)
                                .min(src_h.saturating_sub(1)),
                        ),
                    };
                    let res =
                        crop_rgba8_pixels_buffer(rgba8, src_w, src_h, px_x, px_y, px_w, px_h)?;
                    (res.width, res.height, res.rgba8)
                }
                BatchCropCoordMode::Anchor => {
                    let res = crop_rgba8_anchor_buffer(
                        rgba8,
                        src_w,
                        src_h,
                        map_anchor(anchor),
                        px_w,
                        px_h,
                    )?;
                    (res.width, res.height, res.rgba8)
                }
            }
        }
    };

    let enc_opts = EncodeImageOptions {
        jpeg_quality: output.jpeg_quality.clamp(1, 100),
        ..EncodeImageOptions::default()
    };
    let encoded =
        encode_image_rgba8_with_options(&out_rgba, out_w, out_h, fmt.encoder_ext(), &enc_opts)
            .map_err(|e| format!("encode failed: {e}"))?;

    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fmt.encoder_ext());
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("image");

    let dest = match output.mode {
        BatchOutputMode::OverwriteWithBackup => {
            let mut bak_os = src.as_os_str().to_os_string();
            bak_os.push(".bak");
            let bak_path = PathBuf::from(bak_os);
            if !bak_path.exists() {
                fs::copy(src, &bak_path)
                    .map_err(|e| format!("failed to create backup {}: {e}", bak_path.display()))?;
            }
            src.to_path_buf()
        }
        BatchOutputMode::SaveAlongside => {
            let parent = src.parent().unwrap_or_else(|| Path::new("."));
            unique_dest_path(parent, stem, spec.kind().file_suffix(), ext)
        }
        BatchOutputMode::OutputFolder => {
            let folder = output
                .output_folder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "output folder is required for OutputFolder mode".to_owned())?;
            unique_dest_path(Path::new(folder), stem, "", ext)
        }
    };

    write_bytes_atomically_in_dir(&dest, &encoded)?;
    Ok(dest)
}

/// Execute a batch job synchronously (called from `spawn_blocking` or replay/tests).
pub fn execute_batch_job(
    job_id: u64,
    spec: &BatchSpec,
    paths: &[String],
    output: &BatchOutputOptions,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(BatchJobStatus),
) -> BatchJobSummary {
    let action = spec.kind();
    let total = paths.len();
    let mut items = Vec::with_capacity(total);
    let mut eligible_list: Vec<(String, PathBuf, WritableRasterFormat)> = Vec::new();

    for raw in paths {
        let pb = PathBuf::from(raw);
        match classify_batch_path(&pb) {
            Ok(fmt) => eligible_list.push((raw.clone(), pb, fmt)),
            Err(reason) => items.push(BatchItemOutcome {
                path: raw.clone(),
                output_path: None,
                status: BatchItemStatus::Skipped,
                reason: Some(reason),
            }),
        }
    }

    let eligible = eligible_list.len();
    let mut skipped = items.len();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut processed = 0usize;
    let mut cancelled = false;
    let mut modified_paths = Vec::new();

    on_progress(BatchJobStatus {
        job_id,
        action,
        total,
        eligible,
        processed: 0,
        succeeded: 0,
        skipped,
        failed: 0,
        current_file: eligible_list
            .first()
            .and_then(|(_, p, _)| p.file_name().map(|s| s.to_string_lossy().into_owned())),
        running: true,
        cancelled: false,
    });

    for (raw, pb, fmt) in eligible_list {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            skipped += 1;
            items.push(BatchItemOutcome {
                path: raw,
                output_path: None,
                status: BatchItemStatus::Skipped,
                reason: Some("cancelled".to_owned()),
            });
            continue;
        }

        let current_name = pb.file_name().map(|s| s.to_string_lossy().into_owned());
        on_progress(BatchJobStatus {
            job_id,
            action,
            total,
            eligible,
            processed,
            succeeded,
            skipped,
            failed,
            current_file: current_name,
            running: true,
            cancelled: false,
        });

        match process_single_file(&pb, fmt, spec, output) {
            Ok(out_path) => {
                succeeded += 1;
                let out_str = out_path.to_string_lossy().into_owned();
                modified_paths.push(out_str.clone());
                items.push(BatchItemOutcome {
                    path: raw,
                    output_path: Some(out_str),
                    status: BatchItemStatus::Succeeded,
                    reason: None,
                });
            }
            Err(err) => {
                failed += 1;
                items.push(BatchItemOutcome {
                    path: raw,
                    output_path: None,
                    status: BatchItemStatus::Failed,
                    reason: Some(err),
                });
            }
        }
        processed += 1;
    }

    BatchJobSummary {
        job_id,
        action,
        total,
        eligible,
        succeeded,
        skipped,
        failed,
        cancelled,
        modified_paths,
        items,
    }
}
