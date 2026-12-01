//! Pure non-GUI name-first batched directory scanner & best-effort storage medium classifier (`L2`).
//!
//! Designed for instant image opening in folders of 10,000+ entries across SSD, rotational HDD,
//! NTFS/FUSE mounts, and network shares:
//! - **Zero eager `stat()`**: filters by file name/extension first, then uses `DirEntry::file_type()`
//!   (`d_type` from `getdents64`) before ever touching `metadata()`.
//! - **Lossless `PathBuf` preservation**: arbitrary non-UTF8 Unix filenames and Unicode NFC/NFD
//!   paths remain intact; `display_name` is used only for human presentation and natural sorting.
//! - **Cooperative cancellation**: checks an `AtomicBool` token between batches (`batch_size`)
//!   so switching folders or closing the app aborts large scans immediately.
//! - **Best-effort `VolumeProfile`**: combines `statfs` filesystem magic with Linux sysfs
//!   `queue/rotational` (`ROTA=0` SSD vs `ROTA=1` HDD) without requiring root privileges.
//!
//! Zero framework (`fw-*`), app (`viewer-*`), image decoder, or GUI dependencies.

pub mod browser;
pub mod fs_ops;
#[cfg(feature = "async-io")]
pub mod io_gate;

use std::cmp::Ordering as CmpOrdering;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const DEFAULT_SCAN_BATCH_SIZE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMedium {
    TmpfsOrRam,
    LocalSsd,
    RotationalHdd,
    SlowMountOrFuse,
    NetworkOrRemote,
    Unknown,
}

impl StorageMedium {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TmpfsOrRam => "tmpfs_or_ram",
            Self::LocalSsd => "local_ssd",
            Self::RotationalHdd => "rotational_hdd",
            Self::SlowMountOrFuse => "slow_mount_or_fuse",
            Self::NetworkOrRemote => "network_or_remote",
            Self::Unknown => "unknown",
        }
    }

    /// Returns `true` only when the medium is verified fast random-access storage (`SSD` / `tmpfs`).
    /// Unknown, rotational HDD, FUSE/NTFS, and network shares default to conservative scheduling.
    pub const fn prefers_fast_io(self) -> bool {
        matches!(self, Self::TmpfsOrRam | Self::LocalSsd)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeProfile {
    pub volume_id: u64,
    pub medium: StorageMedium,
    pub fs_type_name: &'static str,
    pub rotational: Option<bool>,
}

impl Default for VolumeProfile {
    fn default() -> Self {
        Self {
            volume_id: 0,
            medium: StorageMedium::Unknown,
            fs_type_name: "unknown",
            rotational: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    pub path: PathBuf,
    pub display_name: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ScanOptions {
    pub batch_size: usize,
    pub include_hidden: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            batch_size: DEFAULT_SCAN_BATCH_SIZE,
            include_hidden: false,
        }
    }
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    Io(std::io::Error),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "directory scan cancelled"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ScanError {}

/// Default image extension predicate for Phase 1–3 (`png`, `jpg`, `jpeg`, ASCII case-insensitive).
pub fn is_supported_image_name(file_name: &OsStr) -> bool {
    let Some(ext) = Path::new(file_name).extension() else {
        return false;
    };
    ext.eq_ignore_ascii_case("png")
        || ext.eq_ignore_ascii_case("jpg")
        || ext.eq_ignore_ascii_case("jpeg")
}

fn is_hidden_os_name(file_name: &OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        file_name.as_bytes().first() == Some(&b'.')
    }
    #[cfg(not(unix))]
    {
        file_name.to_string_lossy().starts_with('.')
    }
}

/// Natural ASCII-case-insensitive string comparison (`img2.jpg` < `img10.jpg`), falling back to
/// exact `OsStr` ordering so distinct filenames (including non-UTF8 bytes) have a strict total order.
pub fn compare_natural_paths(a: &ScannedFile, b: &ScannedFile) -> CmpOrdering {
    match natural_cmp_ignore_ascii_case(&a.display_name, &b.display_name) {
        CmpOrdering::Equal => a.path.as_os_str().cmp(b.path.as_os_str()),
        other => other,
    }
}

pub fn natural_cmp_ignore_ascii_case(a: &str, b: &str) -> CmpOrdering {
    let mut ia = a.as_bytes().iter().copied().peekable();
    let mut ib = b.as_bytes().iter().copied().peekable();

    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut za = 0usize;
                while ia.peek() == Some(&b'0') {
                    ia.next();
                    za += 1;
                }
                let mut zb = 0usize;
                while ib.peek() == Some(&b'0') {
                    ib.next();
                    zb += 1;
                }
                let mut da = Vec::new();
                while let Some(&d) = ia.peek() {
                    if d.is_ascii_digit() {
                        da.push(d);
                        ia.next();
                    } else {
                        break;
                    }
                }
                let mut db = Vec::new();
                while let Some(&d) = ib.peek() {
                    if d.is_ascii_digit() {
                        db.push(d);
                        ib.next();
                    } else {
                        break;
                    }
                }
                match da.len().cmp(&db.len()) {
                    CmpOrdering::Equal => match da.cmp(&db) {
                        CmpOrdering::Equal => match za.cmp(&zb) {
                            CmpOrdering::Equal => continue,
                            // Fewer leading zeros first (`img1` before `img01`) or deterministic tie
                            other => return other,
                        },
                        other => return other,
                    },
                    other => return other,
                }
            }
            (Some(_), Some(_)) => {
                let ca = ia.next().unwrap_or_default().to_ascii_lowercase();
                let cb = ib.next().unwrap_or_default().to_ascii_lowercase();
                match ca.cmp(&cb) {
                    CmpOrdering::Equal => continue,
                    other => return other,
                }
            }
        }
    }
}

/// Perform a metadata-free (`name-first`), batched, cooperatively-cancellable directory scan
/// and sort the matched files once at completion.
pub fn scan_image_files_batched<F, B>(
    dir: &Path,
    options: ScanOptions,
    cancel: &AtomicBool,
    mut accept_name: F,
    mut on_batch: B,
) -> Result<Vec<ScannedFile>, ScanError>
where
    F: FnMut(&OsStr) -> bool,
    B: FnMut(usize),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(ScanError::Cancelled);
    }

    let rd = fs::read_dir(dir).map_err(ScanError::Io)?;
    let batch_size = options.batch_size.max(16);
    let mut out = Vec::new();
    let mut visited_in_batch = 0usize;

    for entry_res in rd {
        visited_in_batch += 1;
        if visited_in_batch >= batch_size {
            if cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled);
            }
            on_batch(out.len());
            visited_in_batch = 0;
        }

        let Ok(entry) = entry_res else {
            continue;
        };

        let file_name = entry.file_name();
        if !options.include_hidden && is_hidden_os_name(&file_name) {
            continue;
        }
        // Filter by filename BEFORE calling file_type() or metadata() so non-image files
        // never incur any stat() syscall even on DT_UNKNOWN filesystems.
        if !accept_name(&file_name) {
            continue;
        }

        let is_regular_file = match entry.file_type() {
            Ok(ft) if ft.is_file() => true,
            Ok(ft) if ft.is_dir() => false,
            Ok(ft) if ft.is_symlink() => fs::metadata(entry.path()).is_ok_and(|m| m.is_file()),
            _ => entry.metadata().is_ok_and(|m| m.is_file()),
        };

        if is_regular_file {
            let display_name = file_name.to_string_lossy().into_owned();
            out.push(ScannedFile {
                path: entry.path(),
                display_name,
            });
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(ScanError::Cancelled);
    }

    out.sort_unstable_by(compare_natural_paths);
    Ok(out)
}

/// Convenience wrapper scanning supported image siblings (`png`, `jpg`, `jpeg`) with no batch hook.
pub fn scan_default_images(
    dir: &Path,
    options: ScanOptions,
    cancel: &AtomicBool,
) -> Result<Vec<ScannedFile>, ScanError> {
    scan_image_files_batched(dir, options, cancel, is_supported_image_name, |_| {})
}

/// Best-effort, rootless storage medium & volume identity probe for `path` (or its parent directory).
pub fn probe_storage_profile(path: &Path) -> VolumeProfile {
    let target = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    probe_storage_profile_impl(target)
}

#[cfg(target_os = "linux")]
fn probe_storage_profile_impl(target: &Path) -> VolumeProfile {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let Ok(meta) = fs::metadata(target) else {
        return VolumeProfile::default();
    };
    let dev = meta.dev();

    let Ok(c_path) = CString::new(target.as_os_str().as_bytes()) else {
        return VolumeProfile {
            volume_id: dev,
            ..VolumeProfile::default()
        };
    };

    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c_path.as_ptr(), &mut sfs) } != 0 {
        return VolumeProfile {
            volume_id: dev,
            ..VolumeProfile::default()
        };
    }

    const TMPFS_MAGIC: i64 = 0x0102_1994;
    const RAMFS_MAGIC: i64 = 0x8584_58f6;
    const EXT4_SUPER_MAGIC: i64 = 0xef53;
    const BTRFS_SUPER_MAGIC: i64 = 0x9123_683e;
    const XFS_SUPER_MAGIC: i64 = 0x5846_5342;
    const F2FS_SUPER_MAGIC: i64 = 0xf2f5_2010;
    const MSDOS_SUPER_MAGIC: i64 = 0x4d44;
    const EXFAT_SUPER_MAGIC: i64 = 0x2011_bab0;
    const FUSE_SUPER_MAGIC: i64 = 0x6573_5546;
    const NTFS_SB_MAGIC: i64 = 0x5346_544e;
    const NTFS3_MAGIC: i64 = 0x7366_746e;
    const SMB2_MAGIC: i64 = 0xfe53_4d42;
    const CIFS_MAGIC: i64 = 0xff53_4d42;
    const NFS_SUPER_MAGIC: i64 = 0x6969;
    const V9FS_MAGIC: i64 = 0x0102_1997;

    let f_type = sfs.f_type as i64;
    match f_type {
        TMPFS_MAGIC | RAMFS_MAGIC => {
            return VolumeProfile {
                volume_id: dev,
                medium: StorageMedium::TmpfsOrRam,
                fs_type_name: "tmpfs",
                rotational: Some(false),
            };
        }
        SMB2_MAGIC | CIFS_MAGIC | NFS_SUPER_MAGIC | V9FS_MAGIC => {
            return VolumeProfile {
                volume_id: dev,
                medium: StorageMedium::NetworkOrRemote,
                fs_type_name: "network",
                rotational: None,
            };
        }
        FUSE_SUPER_MAGIC | NTFS_SB_MAGIC | NTFS3_MAGIC => {
            let rotational = detect_linux_rotational(dev, target);
            let fs_type_name = if f_type == FUSE_SUPER_MAGIC {
                "fuse"
            } else {
                "ntfs"
            };
            let medium = if rotational == Some(true) {
                StorageMedium::RotationalHdd
            } else {
                StorageMedium::SlowMountOrFuse
            };
            return VolumeProfile {
                volume_id: dev,
                medium,
                fs_type_name,
                rotational,
            };
        }
        _ => {}
    }

    let fs_type_name = match f_type {
        EXT4_SUPER_MAGIC => "ext4",
        BTRFS_SUPER_MAGIC => "btrfs",
        XFS_SUPER_MAGIC => "xfs",
        F2FS_SUPER_MAGIC => "f2fs",
        MSDOS_SUPER_MAGIC => "vfat",
        EXFAT_SUPER_MAGIC => "exfat",
        _ => "other",
    };

    let rotational = detect_linux_rotational(dev, target);
    let medium = match rotational {
        Some(false) => StorageMedium::LocalSsd,
        Some(true) => StorageMedium::RotationalHdd,
        None => StorageMedium::Unknown,
    };

    VolumeProfile {
        volume_id: dev,
        medium,
        fs_type_name,
        rotational,
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_rotational(dev: u64, target: &Path) -> Option<bool> {
    let major = libc::major(dev);
    let minor = libc::minor(dev);

    if major != 0 {
        for candidate in [
            format!("/sys/dev/block/{major}:{minor}/queue/rotational"),
            format!("/sys/dev/block/{major}:{minor}/../queue/rotational"),
        ] {
            if let Some(rota) = read_rotational_flag(Path::new(&candidate)) {
                return Some(rota);
            }
        }
    }

    // Anonymous block major == 0 (e.g. btrfs subvolume): resolve backing /dev/<name> via mountinfo
    let canon = fs::canonicalize(target).ok()?;
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let mut best_mount_len = 0usize;
    let mut best_source: Option<String> = None;

    for line in mountinfo.lines() {
        let Some((lhs, rhs)) = line.split_once(" - ") else {
            continue;
        };
        let lhs_fields: Vec<&str> = lhs.split_whitespace().collect();
        let rhs_fields: Vec<&str> = rhs.split_whitespace().collect();
        if lhs_fields.len() < 5 || rhs_fields.len() < 2 {
            continue;
        }
        let mount_point = lhs_fields[4].replace("\\040", " ");
        let mp_path = Path::new(&mount_point);
        if canon.starts_with(mp_path) && mount_point.len() >= best_mount_len {
            best_mount_len = mount_point.len();
            best_source = Some(rhs_fields[1].to_owned());
        }
    }

    let dev_source = best_source?;
    let block_name = dev_source.strip_prefix("/dev/")?;
    for candidate in [
        format!("/sys/class/block/{block_name}/queue/rotational"),
        format!("/sys/class/block/{block_name}/../queue/rotational"),
    ] {
        if let Some(rota) = read_rotational_flag(Path::new(&candidate)) {
            return Some(rota);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn read_rotational_flag(sysfs_path: &Path) -> Option<bool> {
    let raw = fs::read_to_string(sysfs_path).ok()?;
    match raw.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn probe_storage_profile_impl(target: &Path) -> VolumeProfile {
    use std::os::unix::fs::MetadataExt;
    let dev = fs::metadata(target).map(|m| m.dev()).unwrap_or(0);
    VolumeProfile {
        volume_id: dev,
        medium: StorageMedium::Unknown,
        fs_type_name: "unix",
        rotational: None,
    }
}

#[cfg(not(unix))]
fn probe_storage_profile_impl(_target: &Path) -> VolumeProfile {
    VolumeProfile::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort_and_batched_scan_with_cancellation() {
        let dir = std::env::temp_dir().join(format!("comp-dir-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("folder.png")).unwrap();
        fs::write(dir.join("img10.jpg"), b"a").unwrap();
        fs::write(dir.join("img2.JPG"), b"b").unwrap();
        fs::write(dir.join("img1.png"), b"c").unwrap();
        fs::write(dir.join("notes.txt"), b"d").unwrap();
        fs::write(dir.join(".hidden.png"), b"e").unwrap();

        let cancel = AtomicBool::new(false);
        let scanned = scan_default_images(
            &dir,
            ScanOptions {
                batch_size: 16,
                include_hidden: false,
            },
            &cancel,
        )
        .unwrap();

        let names: Vec<&str> = scanned.iter().map(|s| s.display_name.as_str()).collect();
        assert_eq!(names, vec!["img1.png", "img2.JPG", "img10.jpg"]);

        // Pre-cancelled token stops immediately
        let cancelled = AtomicBool::new(true);
        let err = scan_default_images(&dir, ScanOptions::default(), &cancelled).unwrap_err();
        assert!(matches!(err, ScanError::Cancelled));

        // Temp dir storage profile succeeds without root
        let prof = probe_storage_profile(&dir);
        assert_ne!(prof.fs_type_name, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_unix_filenames_losslessly() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let dir = std::env::temp_dir().join(format!("comp-dir-nonutf8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let raw_name = OsString::from_vec(vec![b'p', b'h', 0xFF, b'o', b'.', b'p', b'n', b'g']);
        let full_path = dir.join(&raw_name);
        // Some filesystems (like strict UTF-8 mounts) reject invalid UTF-8 at creation; skip if so.
        if fs::write(&full_path, b"x").is_ok() {
            let cancel = AtomicBool::new(false);
            let scanned = scan_default_images(&dir, ScanOptions::default(), &cancel).unwrap();
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].path, full_path);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
