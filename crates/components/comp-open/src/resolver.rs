//! Unified Open-File & URI Input Resolver shared across Photon applications.
//!
//! Normalizes CLI arguments, `%U` / `file://` desktop URIs, `~/` home prefixes,
//! OS file/folder drag-and-drop items, and direct directory paths without blocking
//! on pixel decoding or eager per-file `stat()` calls.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use comp_dir_scan::{ScanOptions, scan_image_files_batched};

use crate::formats::is_supported_image_filename;
use crate::virtual_path::VirtualEntryRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedOpenPlan {
    /// Single image file target: open immediately on the Foreground zero-wait path
    /// and enumerate sibling images in its parent folder asynchronously in the background.
    SingleFile(PathBuf),
    /// Explicit multi-file list (or pre-enumerated folder contents): open item `0` immediately
    /// and populate the playlist without scanning parent directories.
    ExplicitFiles(Vec<PathBuf>),
    /// User opened a directory that exists on disk, and it contained zero supported images.
    EmptyFolder(PathBuf),
    /// Input list was empty after trimming.
    EmptyInput,
}

/// Normalize a single CLI argument, `file://` URI, or drag-and-drop string into an OS `PathBuf`
/// while preserving raw UTF-8 / Unix filename bytes on percent-decoding (`%20`, `%C3%A9`, etc.).
pub fn decode_uri_or_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches(|c| c == '\r' || c == '\n');
    if trimmed.is_empty() {
        return None;
    }

    if let Some(vref) = VirtualEntryRef::parse_str(trimmed) {
        return Some(vref.to_virtual_path());
    }

    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
        // Handle Windows `file:///C:/...` vs Unix `file:///home/...`
        #[cfg(windows)]
        let normalized_part = if path_part.len() >= 3
            && path_part.as_bytes()[0] == b'/'
            && path_part.as_bytes()[2] == b':'
        {
            &path_part[1..]
        } else {
            path_part
        };
        #[cfg(not(windows))]
        let normalized_part = path_part;

        let decoded_bytes = percent_decode_bytes(normalized_part.as_bytes());
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;
            return Some(PathBuf::from(OsString::from_vec(decoded_bytes)));
        }
        #[cfg(not(unix))]
        {
            return Some(PathBuf::from(
                String::from_utf8_lossy(&decoded_bytes).into_owned(),
            ));
        }
    }

    if let Some(after_tilde) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return Some(PathBuf::from(home).join(after_tilde));
    }

    Some(PathBuf::from(trimmed))
}

pub(crate) fn percent_decode_bytes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Resolve raw CLI/IPC/Drag-Drop inputs (`file://` URIs, file paths, or folder paths)
/// into a deterministic [`ResolvedOpenPlan`].
pub fn resolve_open_inputs(raw_inputs: &[String], cancel: &AtomicBool) -> ResolvedOpenPlan {
    let paths: Vec<PathBuf> = raw_inputs
        .iter()
        .filter_map(|s| decode_uri_or_path(s))
        .collect();
    resolve_open_paths(&paths, cancel)
}

/// Resolve `PathBuf` inputs (e.g. from native dialogs or OS drag-and-drop) into a [`ResolvedOpenPlan`].
pub fn resolve_open_paths(paths: &[PathBuf], cancel: &AtomicBool) -> ResolvedOpenPlan {
    if paths.is_empty() {
        return ResolvedOpenPlan::EmptyInput;
    }

    if paths.len() == 1 {
        let p = &paths[0];
        if p.is_dir() {
            return scan_folder_to_plan(p, cancel);
        }
        return ResolvedOpenPlan::SingleFile(p.clone());
    }

    let mut expanded = Vec::with_capacity(paths.len());
    for p in paths {
        if p.is_dir() {
            if let Ok(scanned) = scan_image_files_batched(
                p,
                ScanOptions::default(),
                cancel,
                is_supported_image_filename,
                |_| {},
            ) {
                expanded.extend(scanned.into_iter().map(|sf| sf.path));
            }
        } else {
            expanded.push(p.clone());
        }
    }

    if expanded.is_empty() {
        if paths[0].is_dir() {
            ResolvedOpenPlan::EmptyFolder(paths[0].clone())
        } else {
            ResolvedOpenPlan::EmptyInput
        }
    } else if expanded.len() == 1 && !paths[0].is_dir() {
        ResolvedOpenPlan::SingleFile(expanded.into_iter().next().unwrap())
    } else {
        ResolvedOpenPlan::ExplicitFiles(expanded)
    }
}

fn scan_folder_to_plan(dir: &Path, cancel: &AtomicBool) -> ResolvedOpenPlan {
    match scan_image_files_batched(
        dir,
        ScanOptions::default(),
        cancel,
        is_supported_image_filename,
        |_| {},
    ) {
        Ok(scanned) if !scanned.is_empty() => {
            ResolvedOpenPlan::ExplicitFiles(scanned.into_iter().map(|sf| sf.path).collect())
        }
        _ => ResolvedOpenPlan::EmptyFolder(dir.to_path_buf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{sniff_format_from_magic, viewer_desktop_mime_string};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn decodes_file_uris_with_spaces_and_unicode_and_sniffs_heic_avif() {
        let p = decode_uri_or_path("file:///home/user/%E1%BA%A2nh%20M%E1%BB%9Bi/test%201.heic")
            .unwrap();
        assert_eq!(p.to_string_lossy(), "/home/user/Ảnh Mới/test 1.heic");

        let heic_hdr = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
        assert_eq!(sniff_format_from_magic(heic_hdr), Some("heic"));

        let heif_hdr = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00mif1";
        assert_eq!(sniff_format_from_magic(heif_hdr), Some("heif"));

        let avif_hdr = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00avifmif1";
        assert_eq!(sniff_format_from_magic(avif_hdr), Some("avif"));

        let mimes = viewer_desktop_mime_string();
        assert!(mimes.contains("image/heic;"));
        assert!(mimes.contains("image/heif;"));
        assert!(mimes.contains("image/webp;"));
        assert!(mimes.contains("application/pdf;"));
        assert!(mimes.contains("application/zip;"));
        assert!(mimes.contains("application/vnd.comicbook+zip;"));
    }

    #[test]
    fn resolves_folder_open_and_single_file_open_cleanly() {
        let dir = std::env::temp_dir().join(format!("comp-open-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("02_b.heic"), b"x").unwrap();
        fs::write(dir.join("01_a.webp"), b"y").unwrap();
        fs::write(dir.join("notes.txt"), b"z").unwrap();

        let cancel = AtomicBool::new(false);
        let plan = resolve_open_paths(std::slice::from_ref(&dir), &cancel);
        match plan {
            ResolvedOpenPlan::ExplicitFiles(files) => {
                assert_eq!(files.len(), 2);
                assert!(files[0].ends_with("01_a.webp"));
                assert!(files[1].ends_with("02_b.heic"));
            }
            other => panic!("unexpected plan: {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
