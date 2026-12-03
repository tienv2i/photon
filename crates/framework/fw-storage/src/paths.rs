//! XDG & sandbox runtime paths isolated by `(app_id/dir_name, profile, instance_id)`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::identity::{AppIdentity, Profile};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPaths {
    pub app_state_dir: PathBuf,
    pub state_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub config_dir: PathBuf,
    pub instance_config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub journal_dir: PathBuf,
    pub screenshot_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub instance_file: PathBuf,
    pub socket_path: PathBuf,
}

impl AppPaths {
    pub fn for_identity(identity: &AppIdentity) -> Self {
        match &identity.profile {
            Profile::Sandbox(root) => {
                Self::for_sandbox(root, &identity.dir_name, &identity.instance_id)
            }
            Profile::Dev | Profile::Prod => {
                let dir_name = &identity.dir_name;
                let inst = &identity.instance_id;
                let app_state_dir = state_home().join(dir_name);
                let state_dir = app_state_dir.join("instances").join(inst);
                let cache_dir = cache_home().join(dir_name).join("instances").join(inst);
                let config_dir = config_home().join(dir_name);
                let instance_config_dir = config_dir.join("instances").join(inst);
                let data_dir = data_home().join(dir_name);
                let runtime_dir = runtime_home().join(dir_name).join("instances").join(inst);
                let socket_path = ipc_socket_path(&runtime_dir, dir_name, inst);
                Self {
                    log_dir: state_dir.join("logs"),
                    journal_dir: state_dir.join("journal"),
                    screenshot_dir: state_dir.join("screenshots"),
                    instance_file: runtime_dir.join("instance.json"),
                    socket_path,
                    app_state_dir,
                    state_dir,
                    cache_dir,
                    config_dir,
                    instance_config_dir,
                    data_dir,
                    runtime_dir,
                }
            }
        }
    }

    pub fn for_sandbox(root: &Path, dir_name: &str, instance_id: &str) -> Self {
        let app_root = root.join(dir_name);
        let app_state_dir = app_root.join("state");
        let state_dir = app_state_dir.join("instances").join(instance_id);
        let cache_dir = app_root.join("cache").join("instances").join(instance_id);
        let config_dir = app_root.join("config");
        let instance_config_dir = config_dir.join("instances").join(instance_id);
        let data_dir = app_root.join("data");
        let runtime_dir = app_root.join("run").join("instances").join(instance_id);
        let socket_path = ipc_socket_path(&runtime_dir, dir_name, instance_id);
        Self {
            log_dir: state_dir.join("logs"),
            journal_dir: state_dir.join("journal"),
            screenshot_dir: state_dir.join("screenshots"),
            instance_file: runtime_dir.join("instance.json"),
            socket_path,
            app_state_dir,
            state_dir,
            cache_dir,
            config_dir,
            instance_config_dir,
            data_dir,
            runtime_dir,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.instance_config_dir.join("config.json")
    }

    pub fn shared_app_config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    pub fn ui_state_file(&self) -> PathBuf {
        self.state_dir.join("ui_state.json")
    }

    pub fn recent_items_file(&self) -> PathBuf {
        self.app_state_dir.join("recent.json")
    }

    pub fn journal_file(&self) -> PathBuf {
        self.journal_dir.join("commands.jsonl")
    }

    pub fn ensure_runtime_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.app_state_dir)?;
        std::fs::create_dir_all(&self.log_dir)?;
        std::fs::create_dir_all(&self.journal_dir)?;
        std::fs::create_dir_all(&self.screenshot_dir)?;
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.instance_config_dir)?;
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(&self.runtime_dir)?;
        if let Some(parent) = self.socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(())
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn ipc_socket_path(runtime_dir: &Path, dir_name: &str, instance_id: &str) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let h = fnv1a_64(runtime_dir.to_string_lossy().as_bytes());
        PathBuf::from(format!(r"\\.\pipe\{dir_name}-{instance_id}-{h:016x}"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let candidate = runtime_dir.join("control.sock");
        // Unix domain socket sun_path limit is typically 108 bytes on Linux (104 on BSD/macOS).
        if candidate.as_os_str().len() <= 100 {
            candidate
        } else {
            let key = format!("{}::{dir_name}::{instance_id}", runtime_dir.display());
            let hash = fnv1a_64(key.as_bytes());
            std::env::temp_dir().join(format!("fw-{hash:016x}.sock"))
        }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn home_dir() -> PathBuf {
    env_path("HOME")
        .or_else(|| env_path("USERPROFILE"))
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(target_os = "windows")]
fn state_home() -> PathBuf {
    env_path("LOCALAPPDATA").unwrap_or_else(home_dir)
}

#[cfg(not(target_os = "windows"))]
fn state_home() -> PathBuf {
    env_path("XDG_STATE_HOME").unwrap_or_else(|| home_dir().join(".local/state"))
}

#[cfg(target_os = "windows")]
fn cache_home() -> PathBuf {
    env_path("LOCALAPPDATA").unwrap_or_else(home_dir)
}

#[cfg(not(target_os = "windows"))]
fn cache_home() -> PathBuf {
    env_path("XDG_CACHE_HOME").unwrap_or_else(|| home_dir().join(".cache"))
}

#[cfg(target_os = "windows")]
fn config_home() -> PathBuf {
    env_path("APPDATA").unwrap_or_else(home_dir)
}

#[cfg(not(target_os = "windows"))]
fn config_home() -> PathBuf {
    env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir().join(".config"))
}

#[cfg(target_os = "windows")]
pub fn data_home() -> PathBuf {
    env_path("LOCALAPPDATA").unwrap_or_else(home_dir)
}

#[cfg(not(target_os = "windows"))]
pub fn data_home() -> PathBuf {
    env_path("XDG_DATA_HOME").unwrap_or_else(|| home_dir().join(".local/share"))
}

#[cfg(target_os = "windows")]
pub fn runtime_home() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(not(target_os = "windows"))]
pub fn runtime_home() -> PathBuf {
    env_path("XDG_RUNTIME_DIR").unwrap_or_else(std::env::temp_dir)
}
