//! Pure headless verification runner (`photon-image-viewer-headless`).
//!
//! Compiles and runs with zero GUI, windowing, thumbnail, or OpenGL/Vulkan dependencies
//! (verified with `DISPLAY` and `WAYLAND_DISPLAY` unset).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use comp_image::DecodeLimits;
use fw_observe::DebugRouter;
use viewer_host::{
    HeadlessExportRequest, HeadlessPrintRequest, HeadlessRegionRequest, HostLaunchConfig,
    StartedViewerHost, replay_journal_file, run_export_headless, run_print_destinations_headless,
    run_print_headless, run_region_job_headless,
};
use viewer_protocol::{
    IoModeSetting, ViewerEditOp, ViewerEditRequest, ViewerExportFormat, ViewerExportOptions,
    ViewerExportRequest, ViewerPdfFit, ViewerPdfLayout, ViewerPdfPaper, ViewerPrintRequest,
    ViewerRegionOperation, ViewerResample,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRegionOperation {
    Ocr,
    Translate,
    #[value(name = "ocr-translate", alias = "both")]
    OcrTranslate,
}

impl From<CliRegionOperation> for ViewerRegionOperation {
    fn from(v: CliRegionOperation) -> Self {
        match v {
            CliRegionOperation::Ocr => Self::Ocr,
            CliRegionOperation::Translate => Self::Translate,
            CliRegionOperation::OcrTranslate => Self::OcrTranslate,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliIoMode {
    Auto,
    Fast,
    Conservative,
    Manual,
}

impl From<CliIoMode> for IoModeSetting {
    fn from(v: CliIoMode) -> Self {
        match v {
            CliIoMode::Auto => Self::Auto,
            CliIoMode::Fast => Self::Fast,
            CliIoMode::Conservative => Self::Conservative,
            CliIoMode::Manual => Self::Manual,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Png,
    Jpeg,
    Webp,
    Tiff,
    Bmp,
    Tga,
    Qoi,
    Gif,
    Ico,
    Pnm,
    Hdr,
    Exr,
    Farbfeld,
    Pdf,
}

impl From<CliExportFormat> for ViewerExportFormat {
    fn from(v: CliExportFormat) -> Self {
        match v {
            CliExportFormat::Png => Self::Png,
            CliExportFormat::Jpeg => Self::Jpeg,
            CliExportFormat::Webp => Self::Webp,
            CliExportFormat::Tiff => Self::Tiff,
            CliExportFormat::Bmp => Self::Bmp,
            CliExportFormat::Tga => Self::Tga,
            CliExportFormat::Qoi => Self::Qoi,
            CliExportFormat::Gif => Self::Gif,
            CliExportFormat::Ico => Self::Ico,
            CliExportFormat::Pnm => Self::Pnm,
            CliExportFormat::Hdr => Self::Hdr,
            CliExportFormat::Exr => Self::Exr,
            CliExportFormat::Farbfeld => Self::Farbfeld,
            CliExportFormat::Pdf => Self::Pdf,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPdfPaper {
    A4,
    Letter,
    #[value(name = "fit-to-image", alias = "fit")]
    FitToImage,
}

impl From<CliPdfPaper> for ViewerPdfPaper {
    fn from(v: CliPdfPaper) -> Self {
        match v {
            CliPdfPaper::A4 => Self::A4,
            CliPdfPaper::Letter => Self::Letter,
            CliPdfPaper::FitToImage => Self::FitToImage,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPdfFit {
    Contain,
    Cover,
    Stretch,
}

impl From<CliPdfFit> for ViewerPdfFit {
    fn from(v: CliPdfFit) -> Self {
        match v {
            CliPdfFit::Contain => Self::Contain,
            CliPdfFit::Cover => Self::Cover,
            CliPdfFit::Stretch => Self::Stretch,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliResample {
    Nearest,
    Bilinear,
    Bicubic,
    Gaussian,
    Lanczos,
}

impl From<CliResample> for ViewerResample {
    fn from(v: CliResample) -> Self {
        match v {
            CliResample::Nearest => Self::Nearest,
            CliResample::Bilinear => Self::Bilinear,
            CliResample::Bicubic => Self::Bicubic,
            CliResample::Gaussian => Self::Gaussian,
            CliResample::Lanczos => Self::Lanczos,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-viewer-headless",
    version,
    about = "Headless service & sandbox replay runner for Photon Viewer"
)]
struct Cli {
    #[arg(long)]
    profile: Option<String>,

    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    #[arg(long, default_value = "default")]
    instance: String,

    #[arg(long)]
    config: Option<PathBuf>,

    #[arg(long)]
    max_dimension: Option<u32>,

    #[arg(long, value_enum)]
    io_mode: Option<CliIoMode>,

    /// Run one-shot deterministic journal replay and print JSON report instead of starting IPC.
    #[arg(long)]
    replay: Option<PathBuf>,

    /// Run one OCR/Translate job on `--region-rect` and print a JSON report (no IPC server).
    #[arg(long, value_enum, requires = "region_rect")]
    region_operation: Option<CliRegionOperation>,

    /// Normalized source rectangle for `--region-operation`, as `x,y,w,h` (`0..1`).
    #[arg(long)]
    region_rect: Option<String>,

    /// Preferred plugin id for the one-shot region job.
    #[arg(long)]
    region_plugin: Option<String>,

    /// Target language for the one-shot region job.
    #[arg(long)]
    region_target_lang: Option<String>,

    /// Source language for the one-shot region job (`auto` = detect).
    #[arg(long)]
    region_source_lang: Option<String>,

    /// Export the first image to this path instead of starting IPC (format from extension).
    #[arg(long)]
    export: Option<PathBuf>,

    /// Override the export container (default: inferred from `--export`).
    #[arg(long, value_enum)]
    export_format: Option<CliExportFormat>,

    /// JPEG / WebP quality for `--export` (`10..=100`).
    #[arg(long, default_value_t = 90)]
    export_quality: u8,

    /// Print the first image through CUPS `lp` instead of starting IPC.
    #[arg(long)]
    print: bool,

    /// CUPS queue for `--print` (default: the system default printer).
    #[arg(long)]
    printer: Option<String>,

    /// Keep the intermediate PDF produced by `--print` at this path.
    #[arg(long)]
    print_pdf: Option<PathBuf>,

    /// List CUPS destinations and exit.
    #[arg(long)]
    printers: bool,

    /// PDF paper preset for `--export *.pdf` / `--print`.
    #[arg(long, value_enum)]
    paper: Option<CliPdfPaper>,

    /// PDF fit mode for `--export *.pdf` / `--print`.
    #[arg(long, value_enum)]
    pdf_fit: Option<CliPdfFit>,

    /// PDF margin in points.
    #[arg(long)]
    pdf_margin: Option<f32>,

    /// Bake the viewer's display rotation/flip into the output.
    #[arg(long, default_value_t = true)]
    include_view_transform: bool,

    /// Quick Edit: rotate the output clockwise by 90/180/270 degrees.
    #[arg(long)]
    rotate: Option<u16>,

    /// Quick Edit: flip horizontally.
    #[arg(long)]
    flip_h: bool,

    /// Quick Edit: flip vertically.
    #[arg(long)]
    flip_v: bool,

    /// Quick Edit: crop to a normalized `x,y,w,h` rectangle.
    #[arg(long)]
    crop: Option<String>,

    /// Quick Edit: resize to `WxH` pixels.
    #[arg(long)]
    resize: Option<String>,

    /// Resample kernel for `--resize`.
    #[arg(long, value_enum)]
    resample: Option<CliResample>,

    #[arg(long)]
    stop_on_error: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial PNG/JPEG files to open.
    files: Vec<String>,
}

/// Parse `x,y,w,h` into a normalized source rectangle (`0..=1`).
fn parse_region_rect(raw: &str) -> Result<[f32; 4], String> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --region-rect '{raw}': expected 4 floats 'x,y,w,h'"))?;
    if parts.len() != 4 {
        return Err(format!(
            "invalid --region-rect '{raw}': expected 4 values 'x,y,w,h', got {}",
            parts.len()
        ));
    }
    let [x, y, w, h] = [parts[0], parts[1], parts[2], parts[3]];
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || w <= 0.0
        || h <= 0.0
        || x + w > 1.0001
        || y + h > 1.0001
    {
        return Err(format!(
            "invalid --region-rect '{raw}': values must satisfy 0<=x,y and x+w,y+h<=1"
        ));
    }
    Ok([x, y, w, h])
}

/// Parse `x,y,w,h` into a normalized crop rect (`0..=1`).
fn parse_crop(raw: &str) -> Result<ViewerEditOp, String> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --crop '{raw}': expected 4 floats 'x,y,w,h'"))?;
    if parts.len() != 4 {
        return Err(format!(
            "invalid --crop '{raw}': expected 4 values 'x,y,w,h', got {}",
            parts.len()
        ));
    }
    let [x, y, width, height] = [parts[0], parts[1], parts[2], parts[3]];
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || width <= 0.0
        || height <= 0.0
        || x + width > 1.0001
        || y + height > 1.0001
    {
        return Err(format!(
            "invalid --crop '{raw}': values must satisfy 0<=x,y and x+w,y+h<=1"
        ));
    }
    Ok(ViewerEditOp::Crop {
        x,
        y,
        width,
        height,
    })
}

/// Parse `WxH` (or `W,H`) into an absolute resize target.
fn parse_resize(raw: &str) -> Result<(u32, u32), String> {
    let cleaned = raw.trim().to_ascii_lowercase().replace('x', ",");
    let parts: Vec<u32> = cleaned
        .split(',')
        .map(|p| p.trim().parse::<u32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --resize '{raw}': expected 'WxH' pixels"))?;
    if parts.len() != 2 || parts[0] == 0 || parts[1] == 0 {
        return Err(format!(
            "invalid --resize '{raw}': expected two positive integers 'WxH'"
        ));
    }
    Ok((parts[0], parts[1]))
}

/// Build the Quick Edit request from the flat `--rotate/--flip-*/--crop/--resize` flags.
fn cli_edit_request(cli: &Cli) -> Result<ViewerEditRequest, String> {
    let mut ops = Vec::new();
    if let Some(degrees) = cli.rotate {
        if !matches!(degrees, 0 | 90 | 180 | 270) {
            return Err(format!(
                "invalid --rotate {degrees}: expected 90, 180, or 270"
            ));
        }
        if degrees != 0 {
            ops.push(ViewerEditOp::Rotate {
                quarters: (degrees / 90) as u8,
            });
        }
    }
    if cli.flip_h {
        ops.push(ViewerEditOp::FlipHorizontal);
    }
    if cli.flip_v {
        ops.push(ViewerEditOp::FlipVertical);
    }
    if let Some(raw) = cli.crop.as_deref() {
        ops.push(parse_crop(raw)?);
    }
    if let Some(raw) = cli.resize.as_deref() {
        let (width, height) = parse_resize(raw)?;
        ops.push(ViewerEditOp::Resize {
            width,
            height,
            resample: cli.resample.unwrap_or(CliResample::Bilinear).into(),
        });
    }
    Ok(ViewerEditRequest {
        ops,
        include_view_transform: cli.include_view_transform,
        include_color_adjust: true,
        color: None,
    })
}

/// Build the shared PDF layout from the flat `--paper/--pdf-fit/--pdf-margin` flags.
fn cli_pdf_layout(cli: &Cli) -> ViewerPdfLayout {
    let mut layout = ViewerPdfLayout::default();
    if let Some(paper) = cli.paper {
        layout.paper = paper.into();
    }
    if let Some(fit) = cli.pdf_fit {
        layout.fit = fit.into();
    }
    if let Some(margin) = cli.pdf_margin {
        layout.margin_pt = margin;
    }
    layout.sanitized()
}

fn decode_limits(cli: &Cli) -> DecodeLimits {
    let mut limits = DecodeLimits::default();
    if let Some(max_dim) = cli.max_dimension {
        limits.max_dimension = max_dim;
        limits.max_pixels = u64::from(max_dim) * u64::from(max_dim);
    }
    limits
}

fn print_json_report(report: Result<serde_json::Value, String>, code: &str) -> ExitCode {
    match report {
        Ok(val) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned())
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{}", serde_json::json!({ "code": code, "message": err }));
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.printers {
        return print_json_report(Ok(run_print_destinations_headless()), "printers_failed");
    }

    if cli.export.is_some() || cli.print {
        let Some(path) = cli.files.first() else {
            eprintln!(
                "{}",
                serde_json::json!({
                    "code": "missing_input",
                    "message": "--export / --print need one image path"
                })
            );
            return ExitCode::FAILURE;
        };
        let path = PathBuf::from(path);
        let edits = match cli_edit_request(&cli) {
            Ok(edits) => edits,
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "invalid_edit", "message": err })
                );
                return ExitCode::FAILURE;
            }
        };
        let layout = cli_pdf_layout(&cli);
        let limits = decode_limits(&cli);

        if cli.print {
            return print_json_report(
                run_print_headless(
                    cli.profile.as_deref(),
                    cli.sandbox_dir.clone(),
                    limits,
                    HeadlessPrintRequest {
                        path,
                        request: ViewerPrintRequest {
                            printer: cli.printer.clone(),
                            pdf_path: cli
                                .print_pdf
                                .as_ref()
                                .map(|p| p.to_string_lossy().into_owned()),
                            layout,
                            edits,
                            pages: None,
                        },
                    },
                ),
                "print_failed",
            );
        }

        let export_path = cli.export.clone().unwrap_or_default();
        let format = match cli.export_format {
            Some(format) => format.into(),
            None => ViewerExportFormat::from_path(&export_path),
        };
        let request = ViewerExportRequest {
            path: export_path.to_string_lossy().into_owned(),
            format,
            quality: cli.export_quality,
            options: ViewerExportOptions::default(),
            layout,
            edits,
        };
        return print_json_report(
            run_export_headless(
                cli.profile.as_deref(),
                cli.sandbox_dir.clone(),
                limits,
                HeadlessExportRequest { path, request },
            ),
            "export_failed",
        );
    }

    if let Some(operation) = cli.region_operation {
        let Some(raw_rect) = cli.region_rect.as_deref() else {
            eprintln!(
                "{}",
                serde_json::json!({
                    "code": "invalid_region_rect",
                    "message": "--region-operation requires --region-rect x,y,w,h"
                })
            );
            return ExitCode::FAILURE;
        };
        let rect = match parse_region_rect(raw_rect) {
            Ok(rect) => rect,
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "invalid_region_rect", "message": err })
                );
                return ExitCode::FAILURE;
            }
        };
        let Some(path) = cli.files.first() else {
            eprintln!(
                "{}",
                serde_json::json!({
                    "code": "missing_input",
                    "message": "--region-operation needs one image path"
                })
            );
            return ExitCode::FAILURE;
        };
        let mut params = std::collections::BTreeMap::new();
        if let Some(lang) = cli.region_source_lang {
            params.insert("source_language".to_owned(), serde_json::json!(lang));
        }
        if let Some(lang) = cli.region_target_lang {
            params.insert("target_language".to_owned(), serde_json::json!(lang));
        }
        let mut limits = DecodeLimits::default();
        if let Some(max_dim) = cli.max_dimension {
            limits.max_dimension = max_dim;
            limits.max_pixels = u64::from(max_dim) * u64::from(max_dim);
        }
        return match run_region_job_headless(
            cli.profile.as_deref(),
            cli.sandbox_dir.clone(),
            limits,
            HeadlessRegionRequest {
                path: PathBuf::from(path),
                rect,
                operation: operation.into(),
                plugin_id: cli.region_plugin,
                params,
            },
        ) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "region_job_failed", "message": err })
                );
                ExitCode::FAILURE
            }
        };
    }

    if let Some(replay_path) = cli.replay.as_deref() {
        let mut limits = DecodeLimits::default();
        if let Some(max_dim) = cli.max_dimension {
            limits.max_dimension = max_dim;
            limits.max_pixels = u64::from(max_dim) * u64::from(max_dim);
        }
        return match replay_journal_file(replay_path, limits, cli.stop_on_error) {
            Ok(val) => {
                let divergences = val["report"]["divergences"].as_u64().unwrap_or(0);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned())
                );
                if divergences == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(2)
                }
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "replay_failed", "message": err })
                );
                ExitCode::FAILURE
            }
        };
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("failed to build tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    let host = match StartedViewerHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile,
            sandbox_dir: cli.sandbox_dir,
            instance: cli.instance,
            mode: "headless".to_owned(),
            config_path: cli.config,
            max_dimension_override: cli.max_dimension,
            io_mode_override: cli.io_mode.map(Into::into),
            initial_files: cli.files,
            with_stderr_log: !cli.quiet_stderr,
            filmstrip_diag: None,
            viewport_diag: None,
            gpu_max_texture_side: None,
            focus_hook: None,
            repaint_hook: None,
        },
        DebugRouter::headless(),
    ) {
        Ok(h) => h,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "startup_failed", "message": err })
            );
            return ExitCode::FAILURE;
        }
    };

    rt.block_on(async move {
        let mut quit_rx = host.quit_rx.clone();
        while !*quit_rx.borrow() {
            if quit_rx.changed().await.is_err() {
                break;
            }
        }
        host.shutdown().await;
    });

    ExitCode::SUCCESS
}
