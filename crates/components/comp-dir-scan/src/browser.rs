//! Domain-agnostic file browser primitives (`comp-dir-scan::browser`):
//! - Metadata-lazy directory listing (`d_type`-first) & subfolder tree probing
//! - On-demand metadata statting (`size`, `modified_ms`)
//! - Human formatting (`format_bytes`, `format_modified_ms`, `entry_kind_label`)
//! - Natural & field-based sorting (`Name`, `Modified`, `Size`, `Kind`)
//! - Substring & regex filtering (`Aa` case sensitivity + `.*` regex)
//! - Virtualized `O(visible)` grid/list viewport range calculation
//! - Thumbnail card sizing ladder (`XS`..`XL`).

use std::cmp::Ordering as CmpOrdering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use regex_automata::meta::Regex;
use regex_automata::util::syntax::Config as RegexSyntaxConfig;

use crate::{is_hidden_os_name, natural_cmp_ignore_ascii_case};

pub const GRID_CONTENT_TOP: f32 = 12.0;
pub const GRID_CARD_META_HEIGHT: f32 = 52.0;
pub const LIST_ROW_HEIGHT: f32 = 30.0;
pub const LIST_CONTENT_TOP: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserSortField {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThumbSize {
    Xs,
    S,
    #[default]
    M,
    L,
    Xl,
}

impl ThumbSize {
    pub const ALL: [Self; 5] = [Self::Xs, Self::S, Self::M, Self::L, Self::Xl];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserScanEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_image: bool,
    pub size: u64,
    pub modified_ms: u64,
    pub kind: String,
}

pub trait BrowserEntryLike {
    fn name(&self) -> &str;
    fn is_dir(&self) -> bool;
    fn size(&self) -> u64;
    fn modified_ms(&self) -> u64;
    fn kind(&self) -> &str;
}

impl BrowserEntryLike for BrowserScanEntry {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_dir(&self) -> bool {
        self.is_dir
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn modified_ms(&self) -> u64 {
        self.modified_ms
    }

    fn kind(&self) -> &str {
        &self.kind
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn format_modified_ms(ms: u64) -> String {
    if ms == 0 {
        return "—".to_owned();
    }
    let secs = (ms / 1000) as i64;
    let days_since_epoch = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let (year, month, day) = civil_from_days(days_since_epoch);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// Howard Hinnant's civil-from-days conversion (zero external date dependency).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

pub fn entry_kind_label(name: &str, is_dir: bool, kind_hint: &str) -> String {
    if !kind_hint.is_empty() {
        return kind_hint.to_owned();
    }
    if is_dir {
        return "Folder".to_owned();
    }
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "FILE".to_owned())
}

pub const fn thumb_card_min_width(size: ThumbSize) -> f32 {
    match size {
        ThumbSize::Xs => 96.0,
        ThumbSize::S => 125.0,
        ThumbSize::M => 155.0,
        ThumbSize::L => 200.0,
        ThumbSize::Xl => 250.0,
    }
}

pub const fn thumb_size_label(size: ThumbSize) -> &'static str {
    match size {
        ThumbSize::Xs => "XS",
        ThumbSize::S => "S",
        ThumbSize::M => "M",
        ThumbSize::L => "L",
        ThumbSize::Xl => "XL",
    }
}

pub fn step_thumb_size(size: ThumbSize, delta: isize) -> Option<ThumbSize> {
    let idx = ThumbSize::ALL.iter().position(|s| *s == size)? as isize + delta;
    if (0..ThumbSize::ALL.len() as isize).contains(&idx) {
        Some(ThumbSize::ALL[idx as usize])
    } else {
        None
    }
}

#[allow(clippy::result_unit_err)]
pub fn compile_filter_regex(query: &str, case_sensitive: bool) -> Result<Option<Regex>, ()> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(None);
    }
    Regex::builder()
        .syntax(RegexSyntaxConfig::new().case_insensitive(!case_sensitive))
        .build(q)
        .map(Some)
        .map_err(|_| ())
}

pub fn entry_name_matches_filter(
    name: &str,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
    compiled_regex: Option<&Regex>,
) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    if use_regex {
        if let Some(re) = compiled_regex {
            return re.is_match(name);
        }
        return false;
    }
    if case_sensitive {
        name.contains(q)
    } else {
        name.to_lowercase().contains(&q.to_lowercase())
    }
}

pub fn sort_browser_entries<T: BrowserEntryLike>(
    items: &mut [T],
    field: BrowserSortField,
    order: SortOrder,
) {
    items.sort_by(|a, b| compare_browser_entries(a, b, field, order));
}

pub fn compare_browser_entries<T: BrowserEntryLike>(
    a: &T,
    b: &T,
    field: BrowserSortField,
    order: SortOrder,
) -> CmpOrdering {
    if a.is_dir() != b.is_dir() {
        return b.is_dir().cmp(&a.is_dir());
    }
    let cmp = match field {
        BrowserSortField::Name => natural_cmp_ignore_ascii_case(a.name(), b.name()),
        BrowserSortField::Modified => a.modified_ms().cmp(&b.modified_ms()),
        BrowserSortField::Size => a.size().cmp(&b.size()),
        BrowserSortField::Kind => entry_kind_label(a.name(), a.is_dir(), a.kind())
            .cmp(&entry_kind_label(b.name(), b.is_dir(), b.kind())),
    };
    let ordered = match order {
        SortOrder::Asc => cmp,
        SortOrder::Desc => cmp.reverse(),
    };
    if ordered == CmpOrdering::Equal {
        natural_cmp_ignore_ascii_case(a.name(), b.name())
    } else {
        ordered
    }
}

/// Probe `(size_bytes, modified_ms)` for a single path on demand.
pub fn probe_entry_metadata(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let size = if meta.is_dir() { 0 } else { meta.len() };
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    (size, modified_ms)
}

/// Fast `d_type`-first directory scan returning folders + files cleanly sorted by name.
/// Hidden files are skipped BEFORE touching `stat()` unless `show_hidden` is true.
/// When `stat_metadata` is false, `size` and `modified_ms` are left `0` (zero `stat()` calls!).
pub fn scan_browser_dir<F>(
    dir: &Path,
    show_hidden: bool,
    stat_metadata: bool,
    cancel: &AtomicBool,
    mut is_image_name: F,
) -> io::Result<Vec<BrowserScanEntry>>
where
    F: FnMut(&Path) -> bool,
{
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    let rd = fs::read_dir(dir)?;
    let mut out = Vec::new();
    let mut count = 0usize;
    for item in rd.flatten() {
        count += 1;
        if count.is_multiple_of(256) && cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        let os_name = item.file_name();
        if !show_hidden && is_hidden_os_name(&os_name) {
            continue;
        }
        let name = os_name.to_string_lossy().into_owned();
        let path = item.path();
        let is_dir = match item.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_file() => false,
            _ => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
        };
        let is_image = !is_dir && is_image_name(&path);
        let (size, modified_ms) = if stat_metadata {
            probe_entry_metadata(&path)
        } else {
            (0, 0)
        };
        let kind = entry_kind_label(&name, is_dir, if is_dir { "Folder" } else { "" });
        out.push(BrowserScanEntry {
            name,
            path,
            is_dir,
            is_image,
            size,
            modified_ms,
            kind,
        });
    }
    Ok(out)
}

/// Fast subfolder-only listing (`d_type`-first, naturally sorted) for the Explorer folder tree.
pub fn list_subdirectories(dir: &Path, show_hidden: bool) -> io::Result<Vec<(String, PathBuf)>> {
    let rd = fs::read_dir(dir)?;
    let mut dirs = Vec::new();
    for item in rd.flatten() {
        let os_name = item.file_name();
        if !show_hidden && is_hidden_os_name(&os_name) {
            continue;
        }
        let path = item.path();
        let is_dir = match item.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_file() => false,
            _ => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
        };
        if is_dir {
            dirs.push((os_name.to_string_lossy().into_owned(), path));
        }
    }
    dirs.sort_by(|a, b| natural_cmp_ignore_ascii_case(&a.0, &b.0));
    Ok(dirs)
}

/// Map a vertical scroll offset + viewport height to a half-open range of entry indices
/// for a fixed-height linear list (Details / List).
pub fn visible_linear_range(
    offset_y: f32,
    viewport_height: f32,
    row_height: f32,
    content_top: f32,
    len: usize,
    overscan_rows: usize,
) -> (usize, usize) {
    if len == 0 {
        return (0, 0);
    }
    let row_height = row_height.max(1.0);
    let content_top = content_top.max(0.0);
    let first_row = ((offset_y - content_top).max(0.0) / row_height).floor() as usize;
    let last_row = (((offset_y + viewport_height.max(0.0) - content_top).max(0.0)) / row_height)
        .ceil() as usize;
    let start_row = first_row.saturating_sub(overscan_rows);
    let end_row = (last_row + overscan_rows + 1).max(start_row + 1);
    let start = start_row.min(len);
    let end = end_row.min(len).max(start);
    (start, end)
}

/// Map a vertical scroll offset + viewport height to a half-open range of entry indices
/// for a responsive grid with `cols` cards per row.
pub fn grid_visible_range(
    offset_y: f32,
    viewport_height: f32,
    card_width: f32,
    cols: usize,
    gap: f32,
    len: usize,
    overscan_rows: usize,
) -> (usize, usize) {
    if len == 0 || cols == 0 {
        return (0, 0);
    }
    let preview_height = (card_width * 0.72).clamp(84.0, 175.0);
    let tile_height = preview_height + GRID_CARD_META_HEIGHT;
    let row_height = (tile_height + gap).max(1.0);
    let (start_row, end_row) = visible_linear_range(
        offset_y,
        viewport_height,
        row_height,
        GRID_CONTENT_TOP,
        len.div_ceil(cols),
        overscan_rows,
    );
    let start = (start_row * cols).min(len);
    let end = (end_row * cols).min(len).max(start);
    (start, end)
}

pub fn list_visible_range(
    offset_y: f32,
    viewport_height: f32,
    len: usize,
    overscan_rows: usize,
) -> (usize, usize) {
    visible_linear_range(
        offset_y,
        viewport_height,
        LIST_ROW_HEIGHT,
        LIST_CONTENT_TOP,
        len,
        overscan_rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_formatting_filtering_and_ranges_work() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(format_modified_ms(0), "—");
        assert_eq!(format_modified_ms(1_700_000_000_000), "2023-11-14 22:13");

        assert_eq!(step_thumb_size(ThumbSize::Xs, -1), None);
        assert_eq!(step_thumb_size(ThumbSize::Xs, 1), Some(ThumbSize::S));
        assert_eq!(step_thumb_size(ThumbSize::Xl, 1), None);

        let re = compile_filter_regex(r"^img_\d+\.png$", false)
            .unwrap()
            .unwrap();
        assert!(entry_name_matches_filter(
            "IMG_042.png",
            r"^img_\d+\.png$",
            false,
            true,
            Some(&re)
        ));
        assert!(compile_filter_regex("[bad", false).is_err());

        let (gs, ge) = grid_visible_range(0.0, 600.0, 155.0, 4, 10.0, 100, 2);
        assert_eq!(gs, 0);
        assert!(ge > 4 && ge <= 100);
        assert_eq!(ge % 4, 0);
        let (ls, le) = list_visible_range(0.0, 300.0, 200, 2);
        assert_eq!(ls, 0);
        assert!(le > 8 && le < 25);
    }

    #[test]
    fn list_subdirectories_and_browser_scan_work() {
        let dir = std::env::temp_dir().join(format!("comp-dir-browser-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub2")).unwrap();
        fs::create_dir_all(dir.join("sub10")).unwrap();
        fs::create_dir_all(dir.join(".hidden_dir")).unwrap();
        fs::write(dir.join("a.png"), b"123").unwrap();
        fs::write(dir.join(".secret.png"), b"456").unwrap();

        let subs = list_subdirectories(&dir, false).unwrap();
        assert_eq!(
            subs.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
            vec!["sub2", "sub10"]
        );

        let cancel = AtomicBool::new(false);
        let mut scanned = scan_browser_dir(&dir, false, true, &cancel, |p| {
            p.extension().and_then(|e| e.to_str()) == Some("png")
        })
        .unwrap();
        sort_browser_entries(&mut scanned, BrowserSortField::Name, SortOrder::Asc);
        assert_eq!(scanned.len(), 3);
        assert!(scanned[0].is_dir && scanned[0].name == "sub2");
        assert!(scanned[1].is_dir && scanned[1].name == "sub10");
        assert!(!scanned[2].is_dir && scanned[2].is_image && scanned[2].size == 3);

        let _ = fs::remove_dir_all(&dir);
    }
}
