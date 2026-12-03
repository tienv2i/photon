//! External clipboard & URI/URL image resolver for `photon-image-editor` (`L3`).
//!
//! Supports 4 clipboard / external paste sources:
//! 1. Direct OS clipboard RGBA image (`ClipboardService::read_rgba_image`)
//! 2. `file:///` URI list (decoded via `comp_open::decode_uri_or_path`)
//! 3. Local image file path (e.g. `/path/to/photo.png` or `~/Pictures/a.webp`)
//! 4. Remote image URL (`http://` / `https://`) fetched asynchronously off the UI thread.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use comp_egui_kit::ClipboardService;
use comp_image::{DecodeLimits, decode_rgba8};
use comp_open::decode_uri_or_path;
use editor_core::SharedClipboardSlot;

const MAX_URL_IMAGE_BYTES: &str = "52428800"; // 50 MiB cap for remote URL paste
const URL_FETCH_TIMEOUT_SECS: &str = "15";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalImageSource {
    LocalFile(PathBuf),
    RemoteUrl(String),
}

#[derive(Debug, Clone)]
pub struct DecodedExternalImage {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    pub label: String,
    pub source_label: String,
}

#[derive(Debug, Clone)]
pub enum ClipboardProbe {
    /// Decoded RGBA image ready to use immediately (from OS clipboard image or local `file:///`).
    Ready(DecodedExternalImage),
    /// Remote `http(s)://` URL detected in clipboard; fetch asynchronously off the UI thread.
    RemoteUrl(String),
    /// Only the internal editor clipboard slot has an image (e.g. copied from a layer in-app).
    InternalSlot { width: u32, height: u32 },
}

/// Parses clipboard text or a user-entered string into a local file path (`file:///` or fs path)
/// or an `http://`/`https://` image URL.
pub fn parse_external_image_source(raw: &str) -> Option<ExternalImageSource> {
    for line in raw.lines() {
        let trimmed = line.trim().trim_matches('"').trim_matches('\'').trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            if !trimmed.contains(char::is_whitespace) {
                return Some(ExternalImageSource::RemoteUrl(trimmed.to_owned()));
            }
            continue;
        }
        if lower.starts_with("file://") {
            if let Some(path) = decode_uri_or_path(trimmed)
                && path.is_file()
            {
                return Some(ExternalImageSource::LocalFile(path));
            }
            continue;
        }
        if (trimmed.starts_with('/') || trimmed.starts_with("~/"))
            && let Some(path) = decode_uri_or_path(trimmed)
            && path.is_file()
        {
            return Some(ExternalImageSource::LocalFile(path));
        }
    }
    None
}

/// Decodes a local image file via `comp-image` into straight RGBA8.
pub fn decode_local_image_file(path: &Path) -> Result<DecodedExternalImage, String> {
    let limits = DecodeLimits {
        max_file_bytes: 256 * 1024 * 1024,
        max_dimension: 16_384,
        max_pixels: 16_384 * 16_384,
    };
    let decoded = decode_rgba8(path, &limits)
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Pasted Image")
        .to_owned();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_owned();
    Ok(DecodedExternalImage {
        width: decoded.width,
        height: decoded.height,
        rgba8: std::sync::Arc::unwrap_or_clone(decoded.rgba8),
        label: stem,
        source_label: file_name,
    })
}

/// Probes OS clipboard (image first, then `file:///` / local path / URL text) and falls back to
/// the internal `SharedClipboardSlot`.
pub fn probe_clipboard_source(
    clipboard: &mut ClipboardService,
    slot: &SharedClipboardSlot,
) -> Option<ClipboardProbe> {
    if let Ok((w, h, rgba8)) = clipboard.read_rgba_image()
        && w > 0
        && h > 0
    {
        return Some(ClipboardProbe::Ready(DecodedExternalImage {
            width: w,
            height: h,
            rgba8,
            label: "Pasted Layer".to_owned(),
            source_label: "Clipboard".to_owned(),
        }));
    }

    if let Ok(text) = clipboard.read_text()
        && let Some(src) = parse_external_image_source(&text)
    {
        match src {
            ExternalImageSource::LocalFile(path) => {
                if let Ok(img) = decode_local_image_file(&path) {
                    return Some(ClipboardProbe::Ready(img));
                }
            }
            ExternalImageSource::RemoteUrl(url) => {
                return Some(ClipboardProbe::RemoteUrl(url));
            }
        }
    }

    slot.read().ok().and_then(|g| {
        g.as_ref().map(|p| ClipboardProbe::InternalSlot {
            width: p.width,
            height: p.height,
        })
    })
}

/// Fetches an image from an `http://`/`https://` URL on a background thread and decodes it via
/// `comp-image`, waking `egui::Context` when finished so the UI thread never blocks.
pub fn spawn_url_image_fetch(
    url: String,
    ctx: egui::Context,
) -> mpsc::Receiver<Result<DecodedExternalImage, String>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("editor-url-paste".to_owned())
        .spawn(move || {
            let res = fetch_and_decode_url_blocking(&url);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    rx
}

fn fetch_and_decode_url_blocking(url: &str) -> Result<DecodedExternalImage, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("Only http:// and https:// URLs are supported".to_owned());
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = std::env::temp_dir().join(format!(
        "photon-editor-url-{}-{stamp}.bin",
        std::process::id()
    ));

    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            URL_FETCH_TIMEOUT_SECS,
            "--max-filesize",
            MAX_URL_IMAGE_BYTES,
            "--proto",
            "=http,https",
            "--user-agent",
            "PhotonImageEditor/0.1",
            "-o",
        ])
        .arg(&tmp_path)
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| format!("Failed to invoke curl for URL image fetch: {e}"))?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("Failed to download image URL (exit {})", output.status)
        } else {
            format!("Failed to download image URL: {stderr}")
        });
    }

    let decoded_res = decode_local_image_file(&tmp_path);
    let _ = std::fs::remove_file(&tmp_path);

    let mut img = decoded_res
        .map_err(|_| "Downloaded URL did not contain a supported image format".to_owned())?;
    let host_or_name = extract_url_label(url);
    img.label = host_or_name.clone();
    img.source_label = host_or_name;
    Ok(img)
}

fn extract_url_label(url: &str) -> String {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let path_part = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    if let Some(last_seg) = path_part.rsplit('/').next()
        && !last_seg.is_empty()
        && last_seg.contains('.')
    {
        return last_seg.to_owned();
    }
    path_part
        .split('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("URL Image")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_https_and_file_uri_sources() {
        assert_eq!(
            parse_external_image_source("  https://example.com/img/cat.png  "),
            Some(ExternalImageSource::RemoteUrl(
                "https://example.com/img/cat.png".to_owned()
            ))
        );
        assert_eq!(
            parse_external_image_source("\"http://cdn.test/photo.webp?w=100\""),
            Some(ExternalImageSource::RemoteUrl(
                "http://cdn.test/photo.webp?w=100".to_owned()
            ))
        );
        assert_eq!(parse_external_image_source("not a url or path"), None);

        let tmp = std::env::temp_dir().join("photon_clipboard_uri_test.png");
        let _ = std::fs::write(&tmp, b"stub");
        let uri = format!("file://{}", tmp.display());
        assert_eq!(
            parse_external_image_source(&uri),
            Some(ExternalImageSource::LocalFile(tmp.clone()))
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
