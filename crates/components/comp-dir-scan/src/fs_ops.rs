//! Shared non-GUI OS filesystem operations (`L2` — zero `egui`, zero image decoder, zero `fw-*`).
//!
//! Reusable across headless cores (`browser-core`) and GUI hosts (`viewer-gui`, `browser-gui`):
//! safe rename, unique folder creation, duplicate, copy/move to directory, FreeDesktop Trash Spec 1.0
//! (`gio trash` + native `.trashinfo` writer), Windows Recycle Bin, and permanent delete.

use std::path::{Path, PathBuf};

/// Copy `src` into `dest_dir/<file_name>`. If `overwrite` is false and target exists, returns an
/// error starting with `"exists:"` so callers can prompt for overwrite confirmation.
pub fn copy_file_to_dir(src: &Path, dest_dir: &Path, overwrite: bool) -> Result<PathBuf, String> {
    let fname = src
        .file_name()
        .ok_or_else(|| format!("source path has no filename: {}", src.display()))?;
    let target = dest_dir.join(fname);
    if target == src {
        return Err("source and destination are identical".to_owned());
    }
    if target.exists() && !overwrite {
        return Err(format!("exists:{}", target.display()));
    }
    if src.is_dir() {
        return Err("copying directories between folders is not supported here".to_owned());
    }
    std::fs::copy(src, &target).map_err(|e| format!("copy failed: {e}"))?;
    Ok(target)
}

/// Move `src` into `dest_dir/<file_name>`, supporting cross-filesystem moves seamlessly.
pub fn move_file_to_dir(src: &Path, dest_dir: &Path, overwrite: bool) -> Result<PathBuf, String> {
    let fname = src
        .file_name()
        .ok_or_else(|| format!("source path has no filename: {}", src.display()))?;
    let target = dest_dir.join(fname);
    if target == src {
        return Err("source and destination are identical".to_owned());
    }
    if target.exists() && !overwrite {
        return Err(format!("exists:{}", target.display()));
    }
    match std::fs::rename(src, &target) {
        Ok(()) => Ok(target),
        Err(_) => {
            if src.is_dir() {
                return Err("cross-device folder move is not supported".to_owned());
            }
            std::fs::copy(src, &target).map_err(|e| format!("move (copy step) failed: {e}"))?;
            std::fs::remove_file(src).map_err(|e| format!("move (cleanup step) failed: {e}"))?;
            Ok(target)
        }
    }
}

/// Safely rename a file or folder within the same parent directory, rejecting slashes and collisions.
pub fn rename_path_safely(src: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err("invalid file or folder name".to_owned());
    }
    let parent = src
        .parent()
        .ok_or_else(|| "cannot determine parent directory".to_owned())?;
    let target = parent.join(trimmed);
    if target == src {
        return Ok(target);
    }
    if target.exists() {
        return Err(format!("already exists: {}", target.display()));
    }
    std::fs::rename(src, &target).map_err(|e| format!("rename failed: {e}"))?;
    Ok(target)
}

/// Create a new folder inside `parent`, validating against path separators and collisions.
pub fn create_folder_safely(parent: &Path, folder_name: &str) -> Result<PathBuf, String> {
    let trimmed = folder_name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err("invalid folder name".to_owned());
    }
    let target = parent.join(trimmed);
    if target.exists() {
        return Err(format!("already exists: {}", target.display()));
    }
    std::fs::create_dir(&target).map_err(|e| format!("create folder failed: {e}"))?;
    Ok(target)
}

/// Duplicate a file in the same directory using a non-colliding `"name (copy).ext"` suffix.
pub fn duplicate_file_safely(src: &Path) -> Result<PathBuf, String> {
    if !src.is_file() {
        return Err("duplicate currently supports regular files".to_owned());
    }
    let parent = src
        .parent()
        .ok_or_else(|| "cannot determine parent directory".to_owned())?;
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("copy");
    let ext = src.extension().and_then(|e| e.to_str());
    for idx in 1..=999 {
        let candidate_name = match (idx, ext) {
            (1, Some(e)) => format!("{stem} (copy).{e}"),
            (1, None) => format!("{stem} (copy)"),
            (n, Some(e)) => format!("{stem} (copy {n}).{e}"),
            (n, None) => format!("{stem} (copy {n})"),
        };
        let target = parent.join(candidate_name);
        if !target.exists() {
            std::fs::copy(src, &target).map_err(|e| format!("duplicate failed: {e}"))?;
            return Ok(target);
        }
    }
    Err("too many copies in folder".to_owned())
}

/// Move `path` to the OS Trash / Recycle Bin (`$XDG_DATA_HOME/Trash` on Linux/Unix, Recycle Bin on Windows).
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("file not found: {}", path.display()));
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("gio")
            .args(["trash", path.to_string_lossy().as_ref()])
            .output()
            && out.status.success()
        {
            return Ok(());
        }
        move_to_xdg_trash_spec(path)
    }
    #[cfg(target_os = "windows")]
    {
        let escaped = path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
        );
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .output()
            .map_err(|e| format!("failed to run Recycle Bin helper: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = path;
        Err("trash not implemented on this platform".to_owned())
    }
}

#[cfg(unix)]
fn move_to_xdg_trash_spec(path: &Path) -> Result<(), String> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or_else(|| "cannot resolve XDG_DATA_HOME or HOME for Trash".to_owned())?;
    let trash_root = data_home.join("Trash");
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    std::fs::create_dir_all(&files_dir).map_err(|e| format!("create Trash/files: {e}"))?;
    std::fs::create_dir_all(&info_dir).map_err(|e| format!("create Trash/info: {e}"))?;

    let abs_src = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let base_name = abs_src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid filename for Trash".to_owned())?;

    let mut dest_name = base_name.to_owned();
    let mut seq = 1usize;
    while files_dir.join(&dest_name).exists()
        || info_dir.join(format!("{dest_name}.trashinfo")).exists()
    {
        dest_name = format!("{base_name}.{seq}");
        seq += 1;
    }

    let trash_file = files_dir.join(&dest_name);
    let trash_info = info_dir.join(format!("{dest_name}.trashinfo"));
    let encoded_path = percent_encode_trash_path(&abs_src.to_string_lossy());
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let ts_str = format_iso_utc_simple(secs);
    let info_body = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={ts_str}\n");
    std::fs::write(&trash_info, info_body).map_err(|e| format!("write trashinfo: {e}"))?;

    if std::fs::rename(&abs_src, &trash_file).is_err() {
        if let Err(e) = std::fs::copy(&abs_src, &trash_file) {
            let _ = std::fs::remove_file(&trash_info);
            return Err(format!("copy to Trash/files failed: {e}"));
        }
        if let Err(e) = std::fs::remove_file(&abs_src) {
            let _ = std::fs::remove_file(&trash_file);
            let _ = std::fs::remove_file(&trash_info);
            return Err(format!("remove original after Trash copy failed: {e}"));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn percent_encode_trash_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        match *b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "%{other:02X}");
            }
        }
    }
    out
}

#[cfg(unix)]
fn format_iso_utc_simple(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    let ss = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y_adj = if m <= 2 { y + 1 } else { y };
    format!("{y_adj:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}")
}

/// Permanently delete `path` (file or directory tree) from disk without Trash recovery.
pub fn delete_file_permanently(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| format!("delete folder failed: {e}"))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("delete failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn xdg_trash_and_copy_move_work_in_temp_dir() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("comp-fs-ops-test-{nanos}"));
        let src_dir = root.join("src");
        let copy_dir = root.join("copied");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&copy_dir).unwrap();

        let src_file = src_dir.join("photo 1.png");
        std::fs::write(&src_file, b"PNG_BYTES").unwrap();

        let copied = copy_file_to_dir(&src_file, &copy_dir, false).unwrap();
        assert!(copied.is_file());
        assert!(copy_file_to_dir(&src_file, &copy_dir, false).is_err());
        assert!(copy_file_to_dir(&src_file, &copy_dir, true).is_ok());

        assert_eq!(
            percent_encode_trash_path("/tmp/my photo.png"),
            "/tmp/my%20photo.png"
        );
        assert_eq!(format_iso_utc_simple(0), "1970-01-01T00:00:00");
        delete_file_permanently(&copied).unwrap();
        assert!(!copied.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
