//! Generic atomic binary and JSON persistence with corruption backup and recovery hooks.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Back up an existing file to `<path>.bak` if present.
pub fn backup_existing_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let mut backup = path.as_os_str().to_os_string();
    backup.push(".bak");
    let backup_path = PathBuf::from(backup);
    fs::copy(path, &backup_path).ok().map(|_| backup_path)
}

/// Write arbitrary `bytes` atomically via a PID+counter sibling temp file (`0o600` on Unix).
pub fn write_bytes_atomically(bytes: &[u8], path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("artifact");
    let tmp = path.with_file_name(format!(".{file_name}.{}.{n}.tmp", std::process::id()));

    let res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Write `value` as pretty-printed JSON atomically via [`write_bytes_atomically`].
pub fn write_json_atomically<T: Serialize>(value: &T, path: &Path) -> std::io::Result<()> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|e| std::io::Error::other(e.to_string()))?;
    bytes.push(b'\n');
    write_bytes_atomically(&bytes, path)
}

/// Load a JSON file, sanitize/migrate it, or recover from corruption/missing file.
pub fn load_json_or_recover<T, FLoad, FMissing>(
    path: &Path,
    label: &str,
    on_load: FLoad,
    on_missing: FMissing,
) -> (T, Option<String>)
where
    T: Serialize + DeserializeOwned,
    FLoad: FnOnce(T) -> (T, bool),
    FMissing: Fn() -> T,
{
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<T>(&text) {
            Ok(parsed) => {
                let (value, should_save) = on_load(parsed);
                let warn = if should_save {
                    write_json_atomically(&value, path)
                        .err()
                        .map(|e| format!("{label} migrated in memory, save failed: {e}"))
                } else {
                    None
                };
                (value, warn)
            }
            Err(error) => {
                let mut corrupt = path.as_os_str().to_os_string();
                corrupt.push(".corrupt");
                let backup = PathBuf::from(corrupt);
                let _ = fs::copy(path, &backup);
                let value = on_missing();
                let _ = write_json_atomically(&value, path);
                (
                    value,
                    Some(format!(
                        "{label} corrupt ({error}); defaults restored, backup kept at {}",
                        backup.display()
                    )),
                )
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let value = on_missing();
            let warn = write_json_atomically(&value, path)
                .err()
                .map(|e| format!("cannot create initial {label}: {e}"));
            (value, warn)
        }
        Err(err) => (
            on_missing(),
            Some(format!("cannot read {label} {}: {err}", path.display())),
        ),
    }
}
