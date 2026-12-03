//! Dynamic live-instance discovery and app selector resolution for `photon-mcp`.

use std::path::{Path, PathBuf};

use fw_shell::{InstanceRecord, discover_live_instances};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredApp {
    /// Short alias derived from `app_id` (e.g. `"viewer"`, `"manager"`, `"editor"`).
    pub alias: String,
    /// Full `alias:instance_id` selector for unambiguous addressing.
    pub target: String,
    pub app_id: String,
    pub profile: String,
    pub instance_id: String,
    pub mode: String,
    pub pid: u32,
    pub socket_path: PathBuf,
}

impl DiscoveredApp {
    pub fn from_record(rec: InstanceRecord) -> Self {
        let alias = derive_app_alias(&rec.app_id, &rec.socket_path);
        let target = format!("{alias}:{}", rec.instance_id);
        Self {
            alias,
            target,
            app_id: rec.app_id,
            profile: rec.profile,
            instance_id: rec.instance_id,
            mode: rec.mode,
            pid: rec.pid,
            socket_path: rec.socket_path,
        }
    }
}

/// Derive a concise lowercase alias from `app_id` (e.g. `io.github.tienv2i.Photon.ImageViewer` ->
/// `viewer`, `io.github.tienv2i.Photon.ImageEditor` -> `editor`, `io.test.Alpha` -> `alpha`).
pub fn derive_app_alias(app_id: &str, socket_path: &Path) -> String {
    let lower_id = app_id.to_ascii_lowercase();
    if lower_id.contains("viewer") {
        return "viewer".to_owned();
    }
    if lower_id.contains("manager") {
        return "manager".to_owned();
    }
    if lower_id.contains("editor") {
        return "editor".to_owned();
    }
    let base_id = app_id
        .trim_end_matches(".Sandbox")
        .trim_end_matches(".sandbox")
        .trim_end_matches(".Dev")
        .trim_end_matches(".dev");
    let last_seg = base_id
        .rsplit('.')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(base_id);
    let cleaned = last_seg
        .trim_end_matches("Dev")
        .trim_end_matches("dev")
        .trim_start_matches("Photon")
        .trim_start_matches("Image");
    if !cleaned.is_empty() {
        return camel_to_kebab(cleaned);
    }
    socket_path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|s| {
            s.trim_start_matches("photon-image-")
                .trim_start_matches("photon-")
                .trim_end_matches("-dev")
                .trim_end_matches("-sandbox")
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_owned())
}

fn camel_to_kebab(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for (idx, ch) in input.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(if ch == '_' {
                '-'
            } else {
                ch.to_ascii_lowercase()
            });
        }
    }
    out.trim_matches('-').to_owned()
}

pub fn discover_apps(
    profile_filter: Option<&str>,
    sandbox_dir: Option<&Path>,
    app_filter: Option<&str>,
    instance_filter: Option<&str>,
) -> Vec<DiscoveredApp> {
    discover_live_instances(profile_filter, sandbox_dir)
        .into_iter()
        .map(DiscoveredApp::from_record)
        .filter(|app| {
            if let Some(af) = app_filter {
                let af_l = af.to_ascii_lowercase();
                if app.alias != af_l
                    && !app.app_id.to_ascii_lowercase().contains(&af_l)
                    && app.target.to_ascii_lowercase() != af_l
                {
                    return false;
                }
            }
            if let Some(inst) = instance_filter
                && app.instance_id != inst
            {
                return false;
            }
            true
        })
        .collect()
}

/// Resolve a selector (`"viewer"`, `"viewer:demo"`, `"editor"`, full `app_id`, or `""` when only
/// one live instance exists) to a single [`DiscoveredApp`].
pub fn resolve_target(
    apps: &[DiscoveredApp],
    selector: Option<&str>,
    default_app: Option<&str>,
) -> Result<DiscoveredApp, String> {
    if apps.is_empty() {
        return Err(
            "no live Photon instances found (start an app or check --profile / --sandbox-dir)"
                .to_owned(),
        );
    }

    let effective = selector
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| default_app.map(str::trim).filter(|s| !s.is_empty()));

    let Some(sel) = effective else {
        if apps.len() == 1 {
            return Ok(apps[0].clone());
        }
        let choices: Vec<&str> = apps.iter().map(|a| a.target.as_str()).collect();
        return Err(format!(
            "multiple live apps found; specify target ({})",
            choices.join(", ")
        ));
    };

    let sel_lower = sel.to_ascii_lowercase();

    // 1. Exact `alias:instance_id` match
    if let Some(found) = apps
        .iter()
        .find(|a| a.target.eq_ignore_ascii_case(&sel_lower))
    {
        return Ok(found.clone());
    }

    // 2. Exact alias match (prefer `default` instance if multiple exist)
    let alias_matches: Vec<&DiscoveredApp> = apps
        .iter()
        .filter(|a| a.alias == sel_lower || a.app_id.eq_ignore_ascii_case(&sel_lower))
        .collect();
    if alias_matches.len() == 1 {
        return Ok(alias_matches[0].clone());
    }
    if alias_matches.len() > 1 {
        if let Some(def) = alias_matches.iter().find(|a| a.instance_id == "default") {
            return Ok((*def).clone());
        }
        let choices: Vec<&str> = alias_matches.iter().map(|a| a.target.as_str()).collect();
        return Err(format!(
            "ambiguous app selector '{sel}'; matches: {}",
            choices.join(", ")
        ));
    }

    // 3. Substring match on `app_id` or `target`
    let partial: Vec<&DiscoveredApp> = apps
        .iter()
        .filter(|a| {
            a.app_id.to_ascii_lowercase().contains(&sel_lower)
                || a.target.to_ascii_lowercase().contains(&sel_lower)
        })
        .collect();
    if partial.len() == 1 {
        return Ok(partial[0].clone());
    }

    let available: Vec<&str> = apps.iter().map(|a| a.target.as_str()).collect();
    Err(format!(
        "unknown or offline Photon app '{sel}'; live instances: [{}]",
        available.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_known_and_custom_aliases() {
        assert_eq!(
            derive_app_alias(
                "io.github.tienv2i.Photon.ImageViewer",
                Path::new("/tmp/x.sock")
            ),
            "viewer"
        );
        assert_eq!(
            derive_app_alias(
                "io.github.tienv2i.Photon.ImageEditor.Dev",
                Path::new("/tmp/x.sock")
            ),
            "editor"
        );
        assert_eq!(
            derive_app_alias(
                "io.github.tienv2i.Photon.RawConverter.Sandbox",
                Path::new("/tmp/x.sock")
            ),
            "raw-converter"
        );
        assert_eq!(
            derive_app_alias("io.test.Alpha.Sandbox", Path::new("/tmp/x.sock")),
            "alpha"
        );
    }
}
