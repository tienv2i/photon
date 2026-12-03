//! Runtime protocol schema probing, tag detection (`"type"` vs `"op"`/`"query"`),
//! plugin manifest scanning, and filtered Code Mode `photon_search` catalog.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use serde::Serialize;
use serde_json::{Value, json};

use crate::discovery::DiscoveredApp;

#[derive(Debug, Clone, Serialize)]
pub struct SchemaEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub tag_field: String,
    pub schema: Value,
}

#[derive(Debug, Clone)]
pub struct AppProtocolMeta {
    pub app_id: String,
    pub version: String,
    pub command_tag: String,
    pub query_tag: String,
    pub capabilities: Value,
    pub commands: Vec<SchemaEntry>,
    pub queries: Vec<SchemaEntry>,
}

#[derive(Debug, Default)]
pub struct SchemaCache {
    entries: HashMap<String, AppProtocolMeta>,
}

impl SchemaCache {
    pub fn get(&self, app_id: &str) -> Option<&AppProtocolMeta> {
        self.entries.get(app_id)
    }

    pub fn insert(&mut self, meta: AppProtocolMeta) {
        self.entries.insert(meta.app_id.clone(), meta);
    }
}

pub async fn probe_protocol_meta(
    app: &DiscoveredApp,
    timeout: Duration,
) -> Result<AppProtocolMeta, String> {
    let connect_timeout = Duration::from_secs(2).min(timeout);

    let caps_req: IpcRequest<Value, Value> = IpcRequest::Capabilities;
    let capabilities = match send_once_timeout::<Value, Value, Value>(
        &app.socket_path,
        &caps_req,
        connect_timeout,
        timeout,
    )
    .await
    {
        Ok(IpcResponse::Capabilities { capabilities }) => {
            serde_json::to_value(capabilities).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    };

    // Probe Query::Schema — Manager/Editor/new-app use `{"query": "schema"}`,
    // whereas Viewer uses `{"type": "schema"}`.
    let mut detected_query_tag = "query".to_owned();
    let schema_val =
        match query_schema_with_tag(&app.socket_path, "query", connect_timeout, timeout).await {
            Ok(v) => v,
            Err(_) => {
                detected_query_tag = "type".to_owned();
                query_schema_with_tag(&app.socket_path, "type", connect_timeout, timeout).await?
            }
        };

    let cmd_root = schema_val
        .get("command")
        .or_else(|| schema_val.get("commands"));
    let qry_root = schema_val
        .get("query")
        .or_else(|| schema_val.get("queries"));

    let command_tag = cmd_root
        .and_then(|v| detect_enum_tag_field(v, &["op", "type", "cmd"]))
        .unwrap_or_else(|| {
            if detected_query_tag == "type" {
                "type".to_owned()
            } else {
                "op".to_owned()
            }
        });

    let query_tag = qry_root
        .and_then(|v| detect_enum_tag_field(v, &["query", "type"]))
        .unwrap_or(detected_query_tag);

    let commands = cmd_root
        .map(|v| extract_variant_entries(v, &command_tag))
        .unwrap_or_default();
    let queries = qry_root
        .map(|v| extract_variant_entries(v, &query_tag))
        .unwrap_or_default();

    Ok(AppProtocolMeta {
        app_id: app.app_id.clone(),
        version: String::new(),
        command_tag,
        query_tag,
        capabilities,
        commands,
        queries,
    })
}

async fn query_schema_with_tag(
    socket_path: &std::path::Path,
    tag: &str,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<Value, String> {
    let req: IpcRequest<Value, Value> = IpcRequest::Query {
        query: json!({ tag: "schema" }),
    };
    let resp: IpcResponse<Value> =
        send_once_timeout(socket_path, &req, connect_timeout, timeout).await?;
    match resp {
        IpcResponse::Query { data } => Ok(data),
        IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
        other => Err(format!("unexpected response to schema query: {other:?}")),
    }
}

pub fn detect_enum_tag_field(schema: &Value, candidates: &[&str]) -> Option<String> {
    let variants = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)?;
    for variant in variants {
        if let Some(props) = variant.get("properties").and_then(Value::as_object) {
            for &cand in candidates {
                if let Some(prop) = props.get(cand)
                    && (prop.get("const").is_some()
                        || prop
                            .get("enum")
                            .and_then(Value::as_array)
                            .is_some_and(|arr| arr.len() == 1))
                {
                    return Some(cand.to_owned());
                }
            }
        }
    }
    None
}

pub fn extract_variant_entries(schema: &Value, tag_field: &str) -> Vec<SchemaEntry> {
    let Some(variants) = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(variants.len());
    for variant in variants {
        let name = variant
            .get("properties")
            .and_then(|p| p.get(tag_field))
            .and_then(|t| {
                t.get("const")
                    .and_then(Value::as_str)
                    .or_else(|| t.get("enum").and_then(Value::as_array)?.first()?.as_str())
            })
            .or_else(|| variant.get("const").and_then(Value::as_str))
            .map(str::to_owned);
        let Some(name) = name else {
            continue;
        };
        let description = variant
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned);
        entries.push(SchemaEntry {
            name,
            description,
            tag_field: tag_field.to_owned(),
            schema: variant.clone(),
        });
    }
    entries
}

pub fn filter_entries(
    entries: &[SchemaEntry],
    query: Option<&str>,
    limit: usize,
) -> Vec<SchemaEntry> {
    let needle = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    entries
        .iter()
        .filter(|entry| match &needle {
            None => true,
            Some(q) => {
                entry.name.to_ascii_lowercase().contains(q)
                    || entry
                        .description
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(q))
                    || entry.schema.to_string().to_ascii_lowercase().contains(q)
            }
        })
        .take(limit)
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredPlugin {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub apps: Vec<String>,
    pub manifest_path: PathBuf,
    pub actions: Value,
}

/// Scan plugin manifests from `$PHOTON_PLUGIN_DIRS` and standard data directories.
pub fn discover_plugins(
    profile: Option<&str>,
    query: Option<&str>,
    app_filter: Option<&str>,
) -> Vec<DiscoveredPlugin> {
    let mut dirs = Vec::new();
    if let Ok(env_dirs) = std::env::var("PHOTON_PLUGIN_DIRS") {
        for part in std::env::split_paths(&env_dirs) {
            if part.is_dir() {
                dirs.push(part);
            }
        }
    }
    let data = fw_storage::data_home();
    let suffix = match profile {
        Some("dev") => "photon-dev",
        _ => "photon",
    };
    let default_dir = data.join(suffix).join("plugins");
    if default_dir.is_dir() {
        dirs.push(default_dir);
    }

    let needle = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let app_l = app_filter.map(str::to_ascii_lowercase);

    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let manifest = entry.path().join("plugin.json");
            if !manifest.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&manifest) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let id = val
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let name = val
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let description = val
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let apps: Vec<String> = val
                .get("apps")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(af) = &app_l
                && !apps.is_empty()
                && !apps.iter().any(|a| a.eq_ignore_ascii_case(af))
            {
                continue;
            }
            if let Some(q) = &needle
                && !id.to_ascii_lowercase().contains(q)
                && !name.to_ascii_lowercase().contains(q)
                && !description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(q))
                && !text.to_ascii_lowercase().contains(q)
            {
                continue;
            }
            let actions = val
                .get("actions")
                .or_else(|| val.get("panels"))
                .cloned()
                .unwrap_or(Value::Null);
            out.push(DiscoveredPlugin {
                id,
                name,
                description,
                apps,
                manifest_path: manifest,
                actions,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tags_and_filters_variants() {
        let viewer_schema = json!({
            "oneOf": [
                {
                    "type": "object",
                    "description": "Navigate to next image",
                    "properties": { "type": { "const": "next" } }
                },
                {
                    "type": "object",
                    "description": "Export current image",
                    "properties": {
                        "type": { "const": "export" },
                        "output": { "type": "string" }
                    }
                }
            ]
        });
        assert_eq!(
            detect_enum_tag_field(&viewer_schema, &["op", "type"]).as_deref(),
            Some("type")
        );
        let entries = extract_variant_entries(&viewer_schema, "type");
        assert_eq!(entries.len(), 2);
        let filtered = filter_entries(&entries, Some("export"), 10);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "export");
    }
}
