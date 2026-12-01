//! Generic application identity, config path precedence, and sanitized JSON config persistence.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{
    AppBranding, AppIdentity, AppPaths, Profile, load_json_or_recover, write_json_atomically,
};

/// Resolve `(AppIdentity, AppPaths)` for any Photon application branding & CLI flags.
pub fn resolve_app_identity(
    branding: AppBranding,
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: Option<&str>,
    app_version: &str,
    protocol_version: u32,
) -> Result<(AppIdentity, AppPaths), String> {
    let resolved_profile = Profile::resolve(profile, sandbox_dir, &branding.env_prefix)?;
    let identity = AppIdentity::new(
        branding,
        resolved_profile,
        instance,
        app_version,
        protocol_version,
    )?;
    let paths = AppPaths::for_identity(&identity);
    Ok((identity, paths))
}

/// Resolve the active `config.json` path following Photon precedence:
/// 1. Explicit `--config` override
/// 2. `<ENV_PREFIX>_CONFIG` environment variable (non-empty)
/// 3. Per-instance `config.json` (if present)
/// 4. Shared per-app `config.json`
pub fn resolve_app_config_path(
    paths: &AppPaths,
    env_prefix: &str,
    explicit_config: Option<&Path>,
) -> PathBuf {
    if let Some(p) = explicit_config {
        return p.to_path_buf();
    }
    if let Ok(env_cfg) = std::env::var(format!("{env_prefix}_CONFIG"))
        && !env_cfg.trim().is_empty()
    {
        return PathBuf::from(env_cfg);
    }
    let inst_cfg = paths.config_file();
    if inst_cfg.is_file() {
        return inst_cfg;
    }
    paths.shared_app_config_file()
}

/// Load a JSON config, sanitize it through `sanitize`, and persist recovered defaults on mismatch.
pub fn load_sanitized_config<T>(path: &Path, label: &str, sanitize: impl FnOnce(T) -> T) -> T
where
    T: DeserializeOwned + Serialize + Default + Clone + PartialEq,
{
    let (cfg, _) = load_json_or_recover(
        path,
        label,
        |loaded: T| {
            let clean = sanitize(loaded.clone());
            let changed = clean != loaded;
            (clean, changed)
        },
        T::default,
    );
    cfg
}

/// Sanitize `cfg` and write it atomically to `path`.
pub fn save_sanitized_config<T>(
    cfg: &T,
    path: &Path,
    sanitize: impl FnOnce(T) -> T,
) -> std::io::Result<()>
where
    T: Serialize + Clone,
{
    let clean = sanitize(cfg.clone());
    write_json_atomically(&clean, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    struct SampleCfg {
        scale: u16,
    }

    #[test]
    fn sanitized_config_roundtrips_and_heals_clamped_values() {
        let dir = std::env::temp_dir().join(format!(
            "fw-storage-cfg-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("config.json");
        save_sanitized_config(&SampleCfg { scale: 999 }, &path, |mut c| {
            c.scale = c.scale.clamp(50, 400);
            c
        })
        .unwrap();
        let loaded: SampleCfg = load_sanitized_config(&path, "sample", |mut c: SampleCfg| {
            c.scale = c.scale.clamp(50, 400);
            c
        });
        assert_eq!(loaded.scale, 400);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
