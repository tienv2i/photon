//! Application identity isolated across `(app_id, profile, instance_id)`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_INSTANCE_ID: &str = "default";

/// Static or caller-supplied branding metadata so any application built on the
/// framework isolates its own XDG directories, IPC sockets, and env overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppBranding {
    pub prod_app_id: String,
    pub dev_app_id: String,
    pub sandbox_app_id: String,
    pub prod_dir_name: String,
    pub dev_dir_name: String,
    pub sandbox_dir_name: String,
    pub prod_display_name: String,
    pub dev_display_name: String,
    pub sandbox_display_name: String,
    pub env_prefix: String,
}

impl AppBranding {
    pub fn simple(slug: &str, app_id_base: &str, display_name: &str, env_prefix: &str) -> Self {
        Self {
            prod_app_id: app_id_base.to_owned(),
            dev_app_id: format!("{app_id_base}.Dev"),
            sandbox_app_id: format!("{app_id_base}.Sandbox"),
            prod_dir_name: slug.to_owned(),
            dev_dir_name: format!("{slug}-dev"),
            sandbox_dir_name: format!("{slug}-sandbox"),
            prod_display_name: display_name.to_owned(),
            dev_display_name: format!("{display_name} (Dev)"),
            sandbox_display_name: format!("{display_name} (Sandbox)"),
            env_prefix: env_prefix.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "root", rename_all = "snake_case")]
pub enum Profile {
    Dev,
    Prod,
    Sandbox(PathBuf),
}

fn current_uid_hint() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_owned())
}

impl Profile {
    /// Resolve profile from explicit CLI flags first, then `<ENV_PREFIX>_SANDBOX_DIR`
    /// / `<ENV_PREFIX>_PROFILE`, falling back to `Dev` in debug builds and `Prod` in release.
    pub fn resolve(
        explicit_profile: Option<&str>,
        explicit_sandbox_dir: Option<PathBuf>,
        env_prefix: &str,
    ) -> Result<Self, String> {
        if let Some(p) = explicit_profile {
            return match p.trim().to_ascii_lowercase().as_str() {
                "dev" => Ok(Self::Dev),
                "prod" => Ok(Self::Prod),
                "sandbox" => {
                    let root = explicit_sandbox_dir
                        .or_else(|| {
                            std::env::var(format!("{env_prefix}_SANDBOX_DIR"))
                                .ok()
                                .filter(|s| !s.trim().is_empty())
                                .map(PathBuf::from)
                        })
                        .unwrap_or_else(|| {
                            std::env::temp_dir().join(format!(
                                "{}-sandbox-{}",
                                env_prefix.to_ascii_lowercase(),
                                current_uid_hint()
                            ))
                        });
                    Ok(Self::Sandbox(root))
                }
                other => Err(format!(
                    "invalid profile '{other}': expected dev, prod, or sandbox"
                )),
            };
        }

        if let Some(dir) = explicit_sandbox_dir {
            return Ok(Self::Sandbox(dir));
        }

        let sandbox_var = format!("{env_prefix}_SANDBOX_DIR");
        if let Ok(dir) = std::env::var(&sandbox_var)
            && !dir.trim().is_empty()
        {
            return Ok(Self::Sandbox(PathBuf::from(dir)));
        }

        let profile_var = format!("{env_prefix}_PROFILE");
        if let Ok(value) = std::env::var(&profile_var) {
            match value.trim().to_ascii_lowercase().as_str() {
                "dev" => return Ok(Self::Dev),
                "prod" => return Ok(Self::Prod),
                "sandbox" => {
                    let root = std::env::temp_dir().join(format!(
                        "{}-sandbox-{}",
                        env_prefix.to_ascii_lowercase(),
                        current_uid_hint()
                    ));
                    return Ok(Self::Sandbox(root));
                }
                _ => {}
            }
        }

        if cfg!(debug_assertions) {
            Ok(Self::Dev)
        } else {
            Ok(Self::Prod)
        }
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Prod => "prod",
            Self::Sandbox(_) => "sandbox",
        }
    }

    pub fn app_id_for<'a>(&self, branding: &'a AppBranding) -> &'a str {
        match self {
            Self::Dev => &branding.dev_app_id,
            Self::Prod => &branding.prod_app_id,
            Self::Sandbox(_) => &branding.sandbox_app_id,
        }
    }

    pub fn dir_name_for<'a>(&self, branding: &'a AppBranding) -> &'a str {
        match self {
            Self::Dev => &branding.dev_dir_name,
            Self::Prod => &branding.prod_dir_name,
            Self::Sandbox(_) => &branding.sandbox_dir_name,
        }
    }

    pub fn display_name_for<'a>(&self, branding: &'a AppBranding) -> &'a str {
        match self {
            Self::Dev => &branding.dev_display_name,
            Self::Prod => &branding.prod_display_name,
            Self::Sandbox(_) => &branding.sandbox_display_name,
        }
    }
}

/// Validate and normalize an instance identifier so it cannot escape directories.
pub fn sanitize_instance_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("instance_id cannot be empty".to_owned());
    }
    if trimmed.len() > 64 {
        return Err("instance_id exceeds 64 characters".to_owned());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("instance_id cannot be '.' or '..'".to_owned());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "instance_id '{trimmed}' contains invalid characters (allowed: [a-zA-Z0-9._-])"
        ));
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppIdentity {
    pub profile: Profile,
    pub branding: AppBranding,
    pub app_id: String,
    pub dir_name: String,
    pub display_name: String,
    pub instance_id: String,
    pub version: String,
    pub protocol_version: u32,
}

impl AppIdentity {
    pub fn new(
        branding: AppBranding,
        profile: Profile,
        instance_id: Option<&str>,
        version: impl Into<String>,
        protocol_version: u32,
    ) -> Result<Self, String> {
        let instance_id = sanitize_instance_id(instance_id.unwrap_or(DEFAULT_INSTANCE_ID))?;
        let app_id = profile.app_id_for(&branding).to_owned();
        let dir_name = profile.dir_name_for(&branding).to_owned();
        let display_name = profile.display_name_for(&branding).to_owned();
        Ok(Self {
            profile,
            branding,
            app_id,
            dir_name,
            display_name,
            instance_id,
            version: version.into(),
            protocol_version,
        })
    }
}
