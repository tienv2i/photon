//! Domain-agnostic process launch locks (`flock`) and `(app_id, profile, instance_id)`
//! instance registration guards with stale-socket detection and automatic cleanup.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fw_storage::{AppIdentity, AppPaths, now_ms, write_json_atomically};
use serde::{Deserialize, Serialize};

pub mod child;
pub mod plugin;
pub use child::{ChildHandle, ChildSpec, MAX_STDIO_FRAME_BYTES, StdioChildPipe};

pub const INSTANCE_SCHEMA_VERSION: u32 = 1;

/// Exclusive file lock held across single-instance startup until the IPC socket is bound.
pub struct LaunchLock {
    #[cfg(unix)]
    _file: std::fs::File,
}

pub fn launch_lock_path(socket_path: &Path) -> PathBuf {
    let name = socket_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("control");
    socket_path.with_file_name(format!("{name}.launch.lock"))
}

/// Acquire an exclusive launch lock for `socket_path` within `timeout`.
pub fn acquire_launch_lock(socket_path: &Path, timeout: Duration) -> std::io::Result<LaunchLock> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::io::AsRawFd;

        let lock_path = launch_lock_path(socket_path);
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));

        let deadline = Instant::now() + timeout;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc == 0 {
                return Ok(LaunchLock { _file: file });
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EWOULDBLOCK)
                && err.raw_os_error() != Some(libc::EAGAIN)
            {
                return Err(err);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("timed out waiting for launch lock {}", lock_path.display()),
                ));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
    }

    #[cfg(not(unix))]
    {
        let _ = (socket_path, timeout);
        Ok(LaunchLock {})
    }
}

/// Metadata written to `instance.json` for discovery and collision verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub schema_version: u32,
    pub app_id: String,
    pub profile: String,
    pub instance_id: String,
    pub mode: String,
    pub pid: u32,
    pub socket_path: PathBuf,
    pub started_at_ms: u64,
}

impl InstanceRecord {
    pub fn for_identity(identity: &AppIdentity, paths: &AppPaths, mode: impl Into<String>) -> Self {
        Self {
            schema_version: INSTANCE_SCHEMA_VERSION,
            app_id: identity.app_id.clone(),
            profile: identity.profile.as_str().to_owned(),
            instance_id: identity.instance_id.clone(),
            mode: mode.into(),
            pid: std::process::id(),
            socket_path: paths.socket_path.clone(),
            started_at_ms: now_ms(),
        }
    }
}

/// Guard that removes `instance.json` and `socket_path` when dropped or explicitly cleaned up.
pub struct InstanceRegistrationGuard {
    instance_file: PathBuf,
    socket_path: PathBuf,
    cleaned: bool,
}

impl InstanceRegistrationGuard {
    pub fn instance_file(&self) -> &Path {
        &self.instance_file
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn cleanup(&mut self) {
        if !self.cleaned {
            let _ = fs::remove_file(&self.instance_file);
            let _ = fs::remove_file(&self.socket_path);
            self.cleaned = true;
        }
    }
}

impl Drop for InstanceRegistrationGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub fn is_socket_alive(socket_path: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::net::UnixStream::connect(socket_path).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = socket_path;
        false
    }
}

/// Register a running instance after verifying no live process owns its socket.
pub fn register_instance(
    paths: &AppPaths,
    record: &InstanceRecord,
) -> std::io::Result<InstanceRegistrationGuard> {
    if paths.instance_file.is_file()
        && let Ok(text) = fs::read_to_string(&paths.instance_file)
        && let Ok(existing) = serde_json::from_str::<InstanceRecord>(&text)
    {
        if existing.pid != record.pid && is_socket_alive(&existing.socket_path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                format!(
                    "instance '{}' of '{}' (mode={}) is already running (pid={})",
                    existing.instance_id, existing.app_id, existing.mode, existing.pid
                ),
            ));
        }
        let _ = fs::remove_file(&paths.instance_file);
    }
    write_json_atomically(record, &paths.instance_file)?;
    Ok(InstanceRegistrationGuard {
        instance_file: paths.instance_file.clone(),
        socket_path: paths.socket_path.clone(),
        cleaned: false,
    })
}

pub fn read_live_instance(paths: &AppPaths) -> Option<InstanceRecord> {
    let text = fs::read_to_string(&paths.instance_file).ok()?;
    let record: InstanceRecord = serde_json::from_str(&text).ok()?;
    if is_socket_alive(&record.socket_path) {
        Some(record)
    } else {
        let _ = fs::remove_file(&paths.instance_file);
        let _ = fs::remove_file(&record.socket_path);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fw_storage::{AppBranding, Profile};

    #[cfg(unix)]
    #[test]
    fn instance_registry_cleans_stale_and_detects_live_collision() {
        use std::os::unix::net::UnixListener;

        let root = std::env::temp_dir().join(format!("fw-shell-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let branding = AppBranding::simple("test-app", "io.test.App", "Test App", "TEST_APP");
        let id = AppIdentity::new(
            branding,
            Profile::Sandbox(root.clone()),
            Some("demo"),
            "0.1",
            1,
        )
        .unwrap();
        let paths = AppPaths::for_identity(&id);
        paths.ensure_runtime_dirs().unwrap();

        // Stale record from dead PID is reclaimed
        let mut stale = InstanceRecord::for_identity(&id, &paths, "headless");
        stale.pid = 999_999;
        write_json_atomically(&stale, &paths.instance_file).unwrap();
        fs::write(&paths.socket_path, b"stale").unwrap();
        assert!(read_live_instance(&paths).is_none());
        assert!(!paths.instance_file.exists());

        // Live socket prevents collision from another PID
        let listener = UnixListener::bind(&paths.socket_path).unwrap();
        let mut live = InstanceRecord::for_identity(&id, &paths, "gui");
        live.pid = std::process::id() + 1;
        let guard = register_instance(&paths, &live).unwrap();
        assert!(read_live_instance(&paths).is_some());

        let contender = InstanceRecord::for_identity(&id, &paths, "headless");
        let err = register_instance(&paths, &contender).err().unwrap();
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

        drop(listener);
        drop(guard);
        assert!(!paths.instance_file.exists());
        assert!(!paths.socket_path.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
