//! Archive & multi-page document container support (`.cbz`, `.zip`, `.pdf`) for `comp-image` (`L2` — `0%` GUI).
//!
//! - `.cbz` / `.zip`: pure-Rust `zip::ZipArchive` central-directory enumeration in natural sort
//!   order and bounded on-demand per-entry byte extraction (`0` full-archive RAM copy).
//! - `.pdf`: lazy on-demand Poppler (`pdfinfo` / `pdftoppm` via stdout `P6` PPM pipe — `0.00 ms`
//!   startup overhead, `0` temp files) with page-dimension probing for smooth Dual/Manhwa layout.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::Command;

use comp_open::{
    ContainerFormatKind, VirtualEntryRef, is_supported_container_path, is_supported_image_filename,
    natural_cmp_ignore_ascii_case,
};
use image::RgbaImage;

use crate::{DecodeLimits, ImageCodecError, check_dimensions};

const PDF_DEFAULT_RENDER_DPI: f32 = 150.0;
const PDF_MAX_RENDER_EDGE: u32 = 4096;

fn is_ignored_archive_entry(name: &str) -> bool {
    if name.starts_with("__MACOSX/") || name.contains("/__MACOSX/") {
        return true;
    }
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.is_empty()
        || base.starts_with("._")
        || base.eq_ignore_ascii_case(".DS_Store")
        || base.eq_ignore_ascii_case("Thumbs.db")
}

/// Enumerate all image pages or PDF pages inside `.cbz`, `.zip`, or `.pdf` in reading order.
pub fn enumerate_container_entries(path: &Path) -> Result<Vec<VirtualEntryRef>, ImageCodecError> {
    let kind = is_supported_container_path(path).ok_or_else(|| {
        ImageCodecError::UnsupportedFormat(
            path.extension()
                .and_then(|s| s.to_str())
                .unwrap_or("container")
                .to_owned(),
        )
    })?;

    match kind {
        ContainerFormatKind::Cbz | ContainerFormatKind::Zip => enumerate_zip_entries(path),
        ContainerFormatKind::Pdf => enumerate_pdf_pages(path),
    }
}

fn enumerate_zip_entries(archive_path: &Path) -> Result<Vec<VirtualEntryRef>, ImageCodecError> {
    let file = File::open(archive_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ImageCodecError::NotFound(archive_path.display().to_string())
        } else {
            ImageCodecError::Io {
                path: archive_path.display().to_string(),
                reason: e.to_string(),
            }
        }
    })?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| ImageCodecError::CorruptImage(format!("invalid ZIP/CBZ archive: {e}")))?;

    let mut matched: Vec<(usize, String)> = Vec::new();
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_owned();
        if is_ignored_archive_entry(&name) {
            continue;
        }
        if is_supported_image_filename(OsStr::new(&name)) {
            matched.push((idx, name));
        }
    }

    if matched.is_empty() {
        return Err(ImageCodecError::UnsupportedFormat(
            "archive contains no supported image files".to_owned(),
        ));
    }

    matched.sort_unstable_by(|a, b| {
        natural_cmp_ignore_ascii_case(&a.1, &b.1).then_with(|| a.0.cmp(&b.0))
    });

    Ok(matched
        .into_iter()
        .map(|(entry_index, entry_name)| VirtualEntryRef::ZipEntry {
            archive_path: archive_path.to_path_buf(),
            entry_index,
            entry_name,
        })
        .collect())
}

/// Read one image entry out of `.cbz` / `.zip` bounded strictly by `limits.max_file_bytes`.
pub fn read_zip_entry_bytes(
    archive_path: &Path,
    entry_index: usize,
    entry_name: &str,
    limits: &DecodeLimits,
) -> Result<(u64, Vec<u8>), ImageCodecError> {
    let file = File::open(archive_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ImageCodecError::NotFound(archive_path.display().to_string())
        } else {
            ImageCodecError::Io {
                path: archive_path.display().to_string(),
                reason: e.to_string(),
            }
        }
    })?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| ImageCodecError::CorruptImage(format!("invalid ZIP/CBZ archive: {e}")))?;

    let idx_match = archive
        .by_index(entry_index)
        .ok()
        .is_some_and(|e| e.name() == entry_name);
    let entry = if idx_match {
        archive
            .by_index(entry_index)
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?
    } else {
        archive.by_name(entry_name).map_err(|e| {
            ImageCodecError::CorruptImage(format!("missing entry {entry_name}: {e}"))
        })?
    };

    let declared_len = entry.size();
    if declared_len > limits.max_file_bytes {
        return Err(ImageCodecError::FileTooLarge {
            actual: declared_len,
            limit: limits.max_file_bytes,
        });
    }

    let mut buf = Vec::with_capacity((declared_len as usize).min(16 * 1024 * 1024));
    entry
        .take(limits.max_file_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ImageCodecError::CorruptImage(format!("failed reading {entry_name}: {e}")))?;
    if buf.len() as u64 > limits.max_file_bytes {
        return Err(ImageCodecError::FileTooLarge {
            actual: buf.len() as u64,
            limit: limits.max_file_bytes,
        });
    }
    Ok((buf.len() as u64, buf))
}

fn enumerate_pdf_pages(pdf_path: &Path) -> Result<Vec<VirtualEntryRef>, ImageCodecError> {
    if !pdf_path.is_file() {
        return Err(ImageCodecError::NotFound(pdf_path.display().to_string()));
    }
    let out = Command::new("pdfinfo")
        .arg(pdf_path)
        .output()
        .map_err(|e| {
            ImageCodecError::UnsupportedFormat(format!(
                "PDF support requires poppler `pdfinfo` (`{e}`)"
            ))
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(ImageCodecError::CorruptImage(format!(
            "pdfinfo failed: {}",
            stderr.trim()
        )));
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let pages = parse_pdfinfo_page_count(&txt).ok_or_else(|| {
        ImageCodecError::CorruptImage("could not read PDF page count from pdfinfo".to_owned())
    })?;
    if pages == 0 {
        return Err(ImageCodecError::CorruptImage(
            "PDF has zero pages".to_owned(),
        ));
    }

    Ok((1..=pages)
        .map(|page_1based| VirtualEntryRef::PdfPage {
            pdf_path: pdf_path.to_path_buf(),
            page_1based,
            total_pages: pages,
        })
        .collect())
}

fn parse_pdfinfo_page_count(stdout: &str) -> Option<u32> {
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            return rest.trim().parse::<u32>().ok();
        }
    }
    None
}

fn parse_pdfinfo_page_dims(stdout: &str, page_1based: u32) -> Option<(f32, f32)> {
    let prefix = "Page";
    let mut w_pt: Option<f32> = None;
    let mut h_pt: Option<f32> = None;
    let mut rot_deg: i32 = 0;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with(prefix) {
            continue;
        }
        if let Some((_, after_page)) = trimmed.split_once(&format!(" {page_1based} ")) {
            let after_page = after_page.trim_start();
            if let Some(size_str) = after_page.strip_prefix("size:")
                && let Some((w_s, rem)) = size_str.trim().split_once('x')
                && let Some(h_s) = rem.split_whitespace().next()
                && let (Ok(w), Ok(h)) = (w_s.trim().parse::<f32>(), h_s.trim().parse::<f32>())
            {
                w_pt = Some(w);
                h_pt = Some(h);
            } else if let Some(rot_str) = after_page.strip_prefix("rot:")
                && let Ok(r) = rot_str.trim().parse::<i32>()
            {
                rot_deg = r;
            }
        }
    }

    let (w, h) = (w_pt?, h_pt?);
    if rot_deg.rem_euclid(180) == 90 {
        Some((h, w))
    } else {
        Some((w, h))
    }
}

/// Probe expected rendered pixel size `[width, height]` of a PDF page (`150 DPI` clamped to `4096`).
pub fn probe_pdf_page_dimensions(
    pdf_path: &Path,
    page_1based: u32,
    limits: &DecodeLimits,
) -> Result<[u32; 2], ImageCodecError> {
    if !pdf_path.is_file() {
        return Err(ImageCodecError::NotFound(pdf_path.display().to_string()));
    }
    let page_arg = page_1based.to_string();
    let out = Command::new("pdfinfo")
        .args(["-f", &page_arg, "-l", &page_arg])
        .arg(pdf_path)
        .output()
        .map_err(|e| {
            ImageCodecError::UnsupportedFormat(format!(
                "PDF support requires poppler `pdfinfo` (`{e}`)"
            ))
        })?;
    if !out.status.success() {
        return Err(ImageCodecError::CorruptImage(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let (w_pt, h_pt) = parse_pdfinfo_page_dims(&txt, page_1based).unwrap_or((595.0, 842.0));
    let raw_w = (w_pt * PDF_DEFAULT_RENDER_DPI / 72.0).round().max(1.0);
    let raw_h = (h_pt * PDF_DEFAULT_RENDER_DPI / 72.0).round().max(1.0);
    let cap = limits.max_dimension.min(PDF_MAX_RENDER_EDGE) as f32;
    let max_side = raw_w.max(raw_h);
    let scale = if max_side > cap { cap / max_side } else { 1.0 };
    let w = (raw_w * scale).round().max(1.0) as u32;
    let h = (raw_h * scale).round().max(1.0) as u32;
    check_dimensions(w, h, limits)?;
    Ok([w, h])
}

/// Rasterize a single PDF page cleanly via `pdftoppm` stdout (`P6` PPM, zero temp files).
pub fn render_pdf_page_rgba8(
    pdf_path: &Path,
    page_1based: u32,
    max_edge_override: Option<u32>,
    limits: &DecodeLimits,
) -> Result<(u64, RgbaImage), ImageCodecError> {
    let file_bytes = fs::metadata(pdf_path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ImageCodecError::NotFound(pdf_path.display().to_string())
            } else {
                ImageCodecError::Io {
                    path: pdf_path.display().to_string(),
                    reason: e.to_string(),
                }
            }
        })?
        .len();

    let page_arg = page_1based.to_string();
    let mut cmd = Command::new("pdftoppm");
    cmd.args(["-f", &page_arg, "-l", &page_arg]);

    if let Some(max_edge) = max_edge_override {
        let cap = max_edge.clamp(64, PDF_MAX_RENDER_EDGE).to_string();
        cmd.args(["-scale-to", &cap]);
    } else {
        let [est_w, est_h] =
            probe_pdf_page_dimensions(pdf_path, page_1based, limits).unwrap_or([1240, 1754]);
        let max_est = est_w.max(est_h);
        if max_est >= PDF_MAX_RENDER_EDGE {
            cmd.args(["-scale-to", &PDF_MAX_RENDER_EDGE.to_string()]);
        } else {
            cmd.args(["-r", "150"]);
        }
    }
    cmd.arg(pdf_path);

    let out = cmd.output().map_err(|e| {
        ImageCodecError::UnsupportedFormat(format!(
            "PDF rendering requires poppler `pdftoppm` (`{e}`)"
        ))
    })?;
    if !out.status.success() {
        return Err(ImageCodecError::CorruptImage(format!(
            "pdftoppm failed on page {page_1based}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    let img = decode_pnm_ppm_stdout(&out.stdout, limits)?;
    Ok((file_bytes, img))
}

fn decode_pnm_ppm_stdout(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    let (magic, w, h, maxval, pixel_off) = parse_pnm_header(bytes)?;
    check_dimensions(w, h, limits)?;
    let px_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| ImageCodecError::CorruptImage("PPM pixel overflow".to_owned()))?;
    let payload = bytes
        .get(pixel_off..)
        .ok_or_else(|| ImageCodecError::CorruptImage("truncated PPM data".to_owned()))?;

    let mut rgba = Vec::with_capacity(px_count * 4);
    match magic.as_slice() {
        b"P6" if maxval <= 255 => {
            if payload.len() < px_count * 3 {
                return Err(ImageCodecError::CorruptImage(
                    "truncated P6 PPM raster".to_owned(),
                ));
            }
            for rgb in payload[..px_count * 3].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        b"P5" if maxval <= 255 => {
            if payload.len() < px_count {
                return Err(ImageCodecError::CorruptImage(
                    "truncated P5 PGM raster".to_owned(),
                ));
            }
            for &g in &payload[..px_count] {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        _ => {
            return Err(ImageCodecError::CorruptImage(
                "unexpected PPM output format from pdftoppm".to_owned(),
            ));
        }
    }

    RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| ImageCodecError::CorruptImage("PPM RGBA buffer mismatch".to_owned()))
}

pub(crate) fn parse_pnm_header(
    bytes: &[u8],
) -> Result<([u8; 2], u32, u32, u32, usize), ImageCodecError> {
    let mut pos = 0usize;
    let mut read_tok = |bytes: &[u8]| -> Option<String> {
        loop {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            break;
        }
        if pos >= bytes.len() {
            return None;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'#' {
            pos += 1;
        }
        std::str::from_utf8(&bytes[start..pos])
            .ok()
            .map(ToOwned::to_owned)
    };

    let m = read_tok(bytes)
        .ok_or_else(|| ImageCodecError::CorruptImage("empty PNM stream".to_owned()))?;
    let m_bytes = m.as_bytes();
    if m_bytes.len() != 2 || !matches!(m_bytes, b"P5" | b"P6") {
        return Err(ImageCodecError::CorruptImage(format!(
            "unsupported PNM magic: {m}"
        )));
    }
    let w: u32 = read_tok(bytes)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ImageCodecError::CorruptImage("missing PNM width".to_owned()))?;
    let h: u32 = read_tok(bytes)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ImageCodecError::CorruptImage("missing PNM height".to_owned()))?;
    let maxval: u32 = read_tok(bytes)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ImageCodecError::CorruptImage("missing PNM maxval".to_owned()))?;
    if pos >= bytes.len() || !bytes[pos].is_ascii_whitespace() {
        return Err(ImageCodecError::CorruptImage(
            "missing PNM raster whitespace separator".to_owned(),
        ));
    }
    pos += 1;
    Ok(([m_bytes[0], m_bytes[1]], w, h, maxval, pos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode_png_rgba8;
    use std::io::Write;

    #[test]
    fn enumerates_and_reads_cbz_and_zip_naturally_ignoring_macos_junk() {
        let dir = std::env::temp_dir().join(format!("comp-image-cbz-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cbz_path = dir.join("manga_vol1.cbz");

        let px_a = [240u8, 40, 40, 255].repeat(24 * 32);
        let px_b = [40u8, 220, 90, 255].repeat(32 * 24);
        let png_a = encode_png_rgba8(24, 32, &px_a).unwrap();
        let png_b = encode_png_rgba8(32, 24, &px_b).unwrap();

        {
            let f = File::create(&cbz_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("__MACOSX/._page10.png", opts).unwrap();
            zw.write_all(b"junk").unwrap();
            zw.start_file("ch1/page10.png", opts).unwrap();
            zw.write_all(&png_b).unwrap();
            zw.start_file("ch1/page2.png", opts).unwrap();
            zw.write_all(&png_a).unwrap();
            zw.start_file("readme.txt", opts).unwrap();
            zw.write_all(b"notes").unwrap();
            zw.finish().unwrap();
        }

        let entries = enumerate_container_entries(&cbz_path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].display_short_name(), "page2.png");
        assert_eq!(entries[1].display_short_name(), "page10.png");

        match &entries[0] {
            VirtualEntryRef::ZipEntry {
                archive_path,
                entry_index,
                entry_name,
            } => {
                let (_, bytes) = read_zip_entry_bytes(
                    archive_path,
                    *entry_index,
                    entry_name,
                    &DecodeLimits::default(),
                )
                .unwrap();
                assert_eq!(bytes, png_a);
            }
            other => panic!("expected zip entry, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enumerates_probes_and_renders_pdf_pages_without_temp_files() {
        let dir = std::env::temp_dir().join(format!("comp-image-pdf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("sample.pdf");

        let pdf = b"%PDF-1.4\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 5 0 R /Resources << >> >> endobj\n\
4 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 6 0 R /Resources << >> >> endobj\n\
5 0 obj << /Length 36 >> stream\n\
0.1 0.6 0.9 rg\n\
20 20 160 260 re f\n\
endstream endobj\n\
6 0 obj << /Length 36 >> stream\n\
0.9 0.2 0.2 rg\n\
20 20 260 160 re f\n\
endstream endobj\n\
xref\n\
0 7\n\
0000000000 65535 f \n\
0000000009 00000 n \n\
0000000058 00000 n \n\
0000000121 00000 n \n\
0000000226 00000 n \n\
0000000331 00000 n \n\
0000000417 00000 n \n\
trailer << /Size 7 /Root 1 0 R >>\n\
startxref\n\
503\n\
%%EOF\n";
        fs::write(&pdf_path, pdf).unwrap();

        let entries = enumerate_container_entries(&pdf_path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].display_short_name(), "Page 1/2");
        assert_eq!(entries[1].display_short_name(), "Page 2/2");

        let [w1, h1] = probe_pdf_page_dimensions(&pdf_path, 1, &DecodeLimits::default()).unwrap();
        let [w2, h2] = probe_pdf_page_dimensions(&pdf_path, 2, &DecodeLimits::default()).unwrap();
        assert!(h1 > w1, "page 1 portrait expected {w1}x{h1}");
        assert!(w2 > h2, "page 2 landscape expected {w2}x{h2}");

        let (_, img1) =
            render_pdf_page_rgba8(&pdf_path, 1, Some(256), &DecodeLimits::default()).unwrap();
        assert!(img1.width().max(img1.height()) <= 256);
        assert!(img1.height() > img1.width());

        let _ = fs::remove_dir_all(&dir);
    }
}
