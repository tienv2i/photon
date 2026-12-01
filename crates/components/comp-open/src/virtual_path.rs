//! Lossless virtual locator URIs for pages/entries inside container formats (`.cbz`, `.zip`, `.pdf`).
//!
//! Uses explicit schemes (`photon-zip://`, `photon-pdf://`) with percent-encoded archive/entry
//! paths so regular filesystem paths containing `#`, `?`, spaces, or non-ASCII UTF-8 bytes
//! never collide with virtual container entries.

use std::path::{Path, PathBuf};

use crate::resolver::percent_decode_bytes;

const ZIP_SCHEME: &str = "photon-zip://";
const PDF_SCHEME: &str = "photon-pdf://";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VirtualEntryRef {
    ZipEntry {
        archive_path: PathBuf,
        entry_index: usize,
        entry_name: String,
    },
    PdfPage {
        pdf_path: PathBuf,
        page_1based: u32,
        total_pages: u32,
    },
}

impl VirtualEntryRef {
    pub fn is_virtual(path: &Path) -> bool {
        path.to_str()
            .is_some_and(|s| s.starts_with(ZIP_SCHEME) || s.starts_with(PDF_SCHEME))
    }

    pub fn parse(path: &Path) -> Option<Self> {
        let s = path.to_str()?;
        Self::parse_str(s)
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        if let Some(rest) = raw.strip_prefix(ZIP_SCHEME) {
            let (arch_enc, query) = rest.split_once('?')?;
            let archive_path = decode_os_path(arch_enc)?;
            let mut idx_opt: Option<usize> = None;
            let mut entry_opt: Option<String> = None;
            for part in query.split('&') {
                if let Some(v) = part.strip_prefix("idx=") {
                    idx_opt = v.parse::<usize>().ok();
                } else if let Some(v) = part.strip_prefix("entry=") {
                    let bytes = percent_decode_bytes(v.as_bytes());
                    entry_opt = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            return Some(Self::ZipEntry {
                archive_path,
                entry_index: idx_opt?,
                entry_name: entry_opt?,
            });
        }
        if let Some(rest) = raw.strip_prefix(PDF_SCHEME) {
            let (pdf_enc, query) = rest.split_once('?')?;
            let pdf_path = decode_os_path(pdf_enc)?;
            let mut page_opt: Option<u32> = None;
            let mut total_opt: Option<u32> = None;
            for part in query.split('&') {
                if let Some(v) = part.strip_prefix("page=") {
                    page_opt = v.parse::<u32>().ok();
                } else if let Some(v) = part.strip_prefix("pages=") {
                    total_opt = v.parse::<u32>().ok();
                }
            }
            let page_1based = page_opt.filter(|&p| p >= 1)?;
            let total_pages = total_opt.unwrap_or(page_1based).max(page_1based);
            return Some(Self::PdfPage {
                pdf_path,
                page_1based,
                total_pages,
            });
        }
        None
    }

    pub fn to_virtual_string(&self) -> String {
        match self {
            Self::ZipEntry {
                archive_path,
                entry_index,
                entry_name,
            } => {
                let arch_enc = encode_os_path(archive_path);
                let name_enc = percent_encode_bytes(entry_name.as_bytes());
                format!("{ZIP_SCHEME}{arch_enc}?idx={entry_index}&entry={name_enc}")
            }
            Self::PdfPage {
                pdf_path,
                page_1based,
                total_pages,
            } => {
                let pdf_enc = encode_os_path(pdf_path);
                format!("{PDF_SCHEME}{pdf_enc}?page={page_1based}&pages={total_pages}")
            }
        }
    }

    pub fn to_virtual_path(&self) -> PathBuf {
        PathBuf::from(self.to_virtual_string())
    }

    pub fn container_path(&self) -> &Path {
        match self {
            Self::ZipEntry { archive_path, .. } => archive_path,
            Self::PdfPage { pdf_path, .. } => pdf_path,
        }
    }

    /// Short caption suitable for Filmstrip tiles and condensed lists.
    pub fn display_short_name(&self) -> String {
        match self {
            Self::ZipEntry { entry_name, .. } => entry_name
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(entry_name)
                .to_owned(),
            Self::PdfPage {
                page_1based,
                total_pages,
                ..
            } => {
                if *total_pages > 0 {
                    format!("Page {page_1based}/{total_pages}")
                } else {
                    format!("Page {page_1based}")
                }
            }
        }
    }

    /// Clean human-readable label for status bar & inspector.
    pub fn display_status_label(&self) -> String {
        let base = self
            .container_path()
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("container");
        match self {
            Self::ZipEntry { .. } => format!("{base} :: {}", self.display_short_name()),
            Self::PdfPage {
                page_1based,
                total_pages,
                ..
            } => format!("{base} :: Page {page_1based}/{total_pages}"),
        }
    }

    pub fn container_format_label(&self) -> &'static str {
        match self {
            Self::ZipEntry { archive_path, .. } => {
                let is_cbz = archive_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cbz"));
                if is_cbz { "cbz" } else { "zip" }
            }
            Self::PdfPage { .. } => "pdf",
        }
    }
}

fn encode_os_path(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        percent_encode_bytes(path.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        percent_encode_bytes(path.to_string_lossy().as_bytes())
    }
}

fn decode_os_path(enc: &str) -> Option<PathBuf> {
    let decoded = percent_decode_bytes(enc.as_bytes());
    if decoded.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        Some(PathBuf::from(
            String::from_utf8_lossy(&decoded).into_owned(),
        ))
    }
}

fn percent_encode_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() + 8);
    for &b in bytes {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_locators_roundtrip_special_chars_and_unicode() {
        let zip_ref = VirtualEntryRef::ZipEntry {
            archive_path: PathBuf::from("/home/user/Ảnh #1/comic book [vol 2].cbz"),
            entry_index: 7,
            entry_name: "ch 01/008 (bonus) #special?.png".to_owned(),
        };
        let vpath = zip_ref.to_virtual_path();
        assert!(VirtualEntryRef::is_virtual(&vpath));
        assert_eq!(VirtualEntryRef::parse(&vpath), Some(zip_ref.clone()));
        assert_eq!(zip_ref.display_short_name(), "008 (bonus) #special?.png");
        assert_eq!(zip_ref.container_format_label(), "cbz");

        let pdf_ref = VirtualEntryRef::PdfPage {
            pdf_path: PathBuf::from("/tmp/Tài liệu #2.pdf"),
            page_1based: 3,
            total_pages: 14,
        };
        let pv = pdf_ref.to_virtual_path();
        assert_eq!(VirtualEntryRef::parse(&pv), Some(pdf_ref.clone()));
        assert_eq!(pdf_ref.display_short_name(), "Page 3/14");
        assert_eq!(pdf_ref.container_format_label(), "pdf");

        // Regular filesystem path with `#` or `?` is never misread as virtual
        assert!(!VirtualEntryRef::is_virtual(Path::new("/tmp/photo #1.png")));
        assert_eq!(VirtualEntryRef::parse(Path::new("/tmp/photo #1.png")), None);
    }
}
