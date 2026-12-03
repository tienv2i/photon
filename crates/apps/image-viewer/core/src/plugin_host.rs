//! Lazy plugin host adapter for `ViewerCore` (registry, snapshots, and generalized action jobs).
//!
//! Design invariants:
//! - **Zero boot cost**: [`PluginHost::registry`] is `None` until the first listing or action.
//!   No plugin directory is scanned, no manifest read and no process spawned at startup.
//! - **Repaint on demand**: workers push ticks only on progress/terminal events; nothing polls per
//!   frame.
//! - **Generation guarding**: every job carries `generation` + `content_generation`; results
//!   from superseded jobs or stale images are discarded silently.
//! - **Capability honesty**: archive/PDF virtual entries never receive a `file_paths` entry;
//!   region actions receive a normalized PNG snapshot instead.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::error::TryRecvError;

use comp_image::encode_png_rgba8;
use fw_protocol::plugin::{
    CAP_FILE_PATH, HOOK_IMAGE_ACTION, HOOK_IMAGE_REGION_ACTION, HOOK_PHOTON_ACTION, JobProgress,
    PLUGIN_SCHEMA_VERSION, PluginActionContext, PluginActionResult, PluginActionTrigger,
    PluginDocumentMeta, PluginHook, PluginOptionsMenuKind, PluginRequest, PluginTargetApp,
    RegionSnapshotDescriptor, SourceRect,
};
use fw_shell::plugin::{
    ENV_PLUGIN_DIRS, PluginActionOutcome, PluginProcessSpec, PluginRegistry, SharedWarmWorkerPool,
    resolve_param_spec_with_models,
};
use viewer_protocol::plugin::{
    PluginActionMaterials, RegionToolState, VIEWER_HOST_CAPABILITIES, ViewerPluginActionRequest,
    ViewerPluginCatalog, ViewerPluginSummary, ViewerRegionSelection, ViewerRejectedPlugin,
    plugin_contrib_id, summarize_availability,
};
use viewer_protocol::{MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_EDGE};

/// Snapshot keep-alive window; stale temporary crops older than this are pruned lazily.
pub const SNAPSHOT_RETENTION: Duration = Duration::from_secs(10 * 60);

/// Decoder-free hook so tests and the GUI runner share one snapshot contract.
pub trait RegionSnapshotSource: Send + Sync {
    /// Return a normalized PNG crop of `[x, y, w, h]` (normalized source coordinates).
    fn crop_to_png(&self, x: f32, y: f32, w: f32, h: f32) -> Result<(u32, u32, Vec<u8>), String>;
}

/// Encode a straight-RGBA8 buffer to PNG for a plugin snapshot.
pub fn encode_region_png(width: u32, height: u32, rgba8: &[u8]) -> Result<Vec<u8>, String> {
    encode_png_rgba8(width, height, rgba8).map_err(|err| err.to_string())
}

/// Crop `(x, y, w, h)` (normalized) out of a straight-RGBA8 full-page buffer.
pub fn crop_rgba8(
    width: u32,
    height: u32,
    rgba8: &[u8],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Result<(u32, u32, Vec<u8>), String> {
    if width == 0 || height == 0 {
        return Err("source image has no pixels".to_owned());
    }
    let expected = width as usize * height as usize * 4;
    if rgba8.len() < expected {
        return Err(format!(
            "source RGBA8 buffer is {} bytes, expected {expected}",
            rgba8.len()
        ));
    }
    let x = x.clamp(0.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let w = w.clamp(0.0, 1.0 - x);
    let h = h.clamp(0.0, 1.0 - y);
    let px0 = (x * width as f32).floor() as u32;
    let py0 = (y * height as f32).floor() as u32;
    let px1 = ((x + w) * width as f32).ceil() as u32;
    let py1 = ((y + h) * height as f32).ceil() as u32;
    let px1 = px1.clamp(px0 + 1, width);
    let py1 = py1.clamp(py0 + 1, height);
    let (cw, ch) = (px1 - px0, py1 - py0);
    if u64::from(cw) * u64::from(ch) * 4 > MAX_SNAPSHOT_BYTES {
        return Err(format!(
            "region is {cw}x{ch} px, exceeding the {} MiB snapshot budget",
            MAX_SNAPSHOT_BYTES / (1024 * 1024)
        ));
    }
    let mut out = Vec::with_capacity(cw as usize * ch as usize * 4);
    for row in py0..py1 {
        let start = ((row as usize * width as usize) + px0 as usize) * 4;
        let end = start + cw as usize * 4;
        out.extend_from_slice(&rgba8[start..end]);
    }
    Ok((cw, ch, out))
}

/// A discovered Viewer-compatible plugin that passed validation, kept with its process spec.
#[derive(Debug, Clone)]
pub struct ResolvedPlugin {
    pub summary: ViewerPluginSummary,
    pub spec: PluginProcessSpec,
    pub keep_warm: bool,
    pub idle_shutdown_ms: u64,
    pub memory_hint_mib: u32,
}

/// Lazy plugin registry + generalized action job coordinator owned by `ViewerCore`.
#[derive(Default)]
pub struct PluginHost {
    registry: Option<Vec<ResolvedPlugin>>,
    catalog: ViewerPluginCatalog,
    dirs: Vec<PathBuf>,
    active: Option<ActiveJob>,
    cancel: Arc<AtomicBool>,
    last_region: Option<(f32, f32, f32, f32)>,
    next_job: u64,
    /// Highest generation this host issued (also read in tests).
    latest_generation: u64,
    snapshot_root: PathBuf,
    /// Byte budget for one snapshot (config-driven).
    snapshot_budget: u64,
    /// Per-job timeout (config-driven).
    job_timeout: Duration,
    /// Keep-warm worker pool shared across plugin jobs (LRU RAM budget + idle reclaim).
    warm_pool: SharedWarmWorkerPool,
    /// Human-readable last plugin error (cleared on next successful run).
    pub last_error: Option<String>,
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.warm_pool.shutdown();
    }
}

struct ActiveJob {
    job_id: String,
    plugin_id: String,
    action_id: String,
    panel_id: Option<String>,
    panel_unique_id: Option<String>,
    region_id: Option<String>,
    generation: u64,
    content_generation: u64,
    preview: bool,
    started: Instant,
    cancel: Arc<AtomicBool>,
    /// Single event stream (progress + terminal); nothing polls per frame.
    tick: Receiver<PluginTick>,
}

#[derive(Debug, Clone)]
pub enum JobOutcome {
    ActionResult(Box<PluginActionResult>),
    Failed { code: String, message: String },
    Cancelled,
}

/// Wire result polled by the core `handle_custom` loop.
#[derive(Debug, Clone)]
pub enum PluginTick {
    Progress {
        job_id: String,
        plugin_id: String,
        panel_unique_id: Option<String>,
        progress: JobProgress,
    },
    Finished {
        job_id: String,
        plugin_id: String,
        action_id: String,
        panel_id: Option<String>,
        panel_unique_id: Option<String>,
        region_id: Option<String>,
        preview: bool,
        /// Monotonic job generation (results from older generations are discarded).
        generation: u64,
        /// Content generation of the image the job ran against.
        content_generation: u64,
        outcome: JobOutcome,
    },
}

impl PluginHost {
    pub fn new(snapshot_root: PathBuf) -> Self {
        let mut host = Self::default();
        host.snapshot_root = snapshot_root;
        host.snapshot_budget = MAX_SNAPSHOT_BYTES;
        host.job_timeout = Duration::from_secs(120);
        host
    }

    /// Apply config-driven budgets (snapshot bytes, job timeout).
    pub fn set_limits(&mut self, snapshot_budget: u64, job_timeout: Duration) {
        self.snapshot_budget = snapshot_budget.max(1024 * 1024);
        self.job_timeout = job_timeout;
    }

    /// True while a job is in flight.
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn catalog(&self) -> Option<&ViewerPluginCatalog> {
        self.registry.as_ref().map(|_| &self.catalog)
    }

    pub fn is_discovered(&self) -> bool {
        self.registry.is_some()
    }

    pub fn has_active_job(&self) -> bool {
        self.active.is_some()
    }

    /// Active `(plugin_id, job_id)` if a job is currently running.
    pub fn active_job_info(&self) -> Option<(&str, &str)> {
        self.active
            .as_ref()
            .map(|a| (a.plugin_id.as_str(), a.job_id.as_str()))
    }

    /// Number of Viewer-targeted plugins found in discovery (0 before lazy discovery).
    pub fn discovered_count(&self) -> usize {
        self.registry.as_ref().map_or(0, Vec::len)
    }

    /// Discover plugins (lazy). `refresh` re-reads manifests; cached results otherwise.
    pub fn ensure_discovered(&mut self, refresh: bool, profile: Option<&str>) {
        if self.registry.is_some() && !refresh {
            return;
        }
        let host_caps = Self::granted_capabilities();
        let dirs = match std::env::var(ENV_PLUGIN_DIRS) {
            Ok(raw) => fw_shell::plugin::resolve_plugin_dirs(Some(&raw), profile),
            Err(_) => fw_shell::plugin::resolve_plugin_dirs(None, profile),
        };
        self.dirs = dirs.clone();
        let registry = PluginRegistry::discover_for_app(
            dirs.clone(),
            &host_caps,
            Some(PluginTargetApp::Viewer),
        );

        let user_cfg = fw_shell::plugin::load_plugins_user_config(None);
        let mut resolved = Vec::new();
        let mut summaries = Vec::new();
        for plugin in registry.plugins() {
            if !plugin.supports_app(PluginTargetApp::Viewer) {
                continue;
            }
            let (cap_ok, mut missing) = summarize_availability(&plugin.availability);
            let user_enabled = user_cfg.is_enabled(&plugin.manifest.id);
            if !user_enabled {
                missing.push("disabled in Plugins settings".to_owned());
            }
            let available = cap_ok && user_enabled;
            let params = plugin
                .manifest
                .params
                .iter()
                .map(|param| resolve_param_spec_with_models(param, &plugin.manifest.models))
                .collect();
            let summary = ViewerPluginSummary {
                id: plugin.manifest.id.clone(),
                name: plugin.manifest.name.clone(),
                version: plugin.manifest.version.clone(),
                description: plugin.manifest.description.clone(),
                available,
                enabled: user_enabled,
                missing_capabilities: missing,
                apps: plugin.manifest.apps.clone(),
                hooks: plugin.manifest.hooks.clone(),
                params,
                models: plugin.manifest.models.clone(),
                contributions: plugin.manifest.contributions.clone(),
                granted_capabilities: host_caps.clone(),
                user_params: user_cfg.params_for(&plugin.manifest.id),
            };
            summaries.push(summary.clone());
            resolved.push(ResolvedPlugin {
                summary,
                spec: plugin.process_spec(),
                keep_warm: plugin.manifest.runtime.keep_warm,
                idle_shutdown_ms: plugin.manifest.runtime.idle_shutdown_ms,
                memory_hint_mib: plugin.manifest.memory_hint_mib,
            });
        }

        self.catalog = ViewerPluginCatalog {
            plugins: summaries,
            rejected: registry
                .rejected()
                .iter()
                .map(|rejected| ViewerRejectedPlugin {
                    manifest_path: rejected.manifest_path.to_string_lossy().into_owned(),
                    code: rejected.code.clone(),
                    message: rejected.message.clone(),
                })
                .collect(),
            search_dirs: dirs
                .iter()
                .map(|dir| dir.to_string_lossy().into_owned())
                .collect(),
        };
        self.registry = Some(resolved);
    }

    /// Refresh cached `user_params` on an already-discovered plugin after `SetPluginParams`.
    pub fn update_cached_user_params(
        &mut self,
        plugin_id: &str,
        params: BTreeMap<String, serde_json::Value>,
    ) {
        if let Some(resolved) = self.registry.as_mut() {
            for item in resolved.iter_mut() {
                if item.summary.id == plugin_id {
                    item.summary.user_params = params.clone();
                }
            }
        }
        for summary in &mut self.catalog.plugins {
            if summary.id == plugin_id {
                summary.user_params = params.clone();
            }
        }
    }

    fn find_plugin(&self, id: &str) -> Option<&ResolvedPlugin> {
        let registry = self.registry.as_ref()?;
        registry
            .iter()
            .find(|plugin| plugin.summary.available && plugin.summary.id == id)
    }

    /// Explain why a requested plugin cannot run.
    pub fn rejection_message(&self, plugin_id: &str) -> String {
        match self.registry.as_ref() {
            None => "plugin discovery has not run yet; send `plugin_list` first".to_owned(),
            Some(registry) if registry.is_empty() => format!(
                "no viewer plugin found for '{plugin_id}'; searched {}",
                self.dirs
                    .iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(registry) => {
                if let Some(plugin) = registry.iter().find(|p| p.summary.id == plugin_id) {
                    if !plugin.summary.available {
                        return format!(
                            "{} is unavailable ({})",
                            plugin.summary.id,
                            plugin.summary.missing_capabilities.join(", ")
                        );
                    }
                    format!(
                        "plugin '{}' cannot run the requested action",
                        plugin.summary.id
                    )
                } else {
                    format!("plugin '{plugin_id}' is not installed or does not target viewer")
                }
            }
        }
    }

    fn resolve_action_hook(
        summary: &ViewerPluginSummary,
        requested_hook: Option<&str>,
        action_id: &str,
        panel_id: Option<&str>,
        has_region: bool,
    ) -> Result<String, String> {
        if let Some(explicit) = requested_hook.map(str::trim).filter(|s| !s.is_empty()) {
            if summary.supports_hook(explicit) {
                return Ok(explicit.to_owned());
            }
            return Err(format!(
                "plugin '{}' does not declare hook {explicit}",
                summary.id
            ));
        }

        if let Some(pid) = panel_id
            && let Some(panel) = summary
                .contributions
                .sidebar_panels
                .iter()
                .find(|p| p.id == pid)
            && let Some(hook) = panel
                .actions
                .iter()
                .find(|a| a.id == action_id)
                .and_then(|a| a.hook.as_deref())
            && summary.supports_hook(hook)
        {
            return Ok(hook.to_owned());
        }

        let contributed_hook = summary
            .contributions
            .quick_actions
            .iter()
            .find_map(|qa| match &qa.trigger {
                PluginActionTrigger::RunAction {
                    action_id: aid,
                    hook,
                } if qa.id == action_id || aid == action_id => hook.as_deref(),
                _ => None,
            })
            .or_else(|| {
                summary
                    .contributions
                    .context_menus
                    .iter()
                    .find_map(|cm| match &cm.trigger {
                        PluginActionTrigger::RunAction {
                            action_id: aid,
                            hook,
                        } if cm.id == action_id || aid == action_id => hook.as_deref(),
                        _ => None,
                    })
            })
            .or_else(|| {
                summary
                    .contributions
                    .options_menus
                    .iter()
                    .find_map(|om| match &om.kind {
                        PluginOptionsMenuKind::RunAction {
                            action_id: aid,
                            hook,
                        } if om.id == action_id || aid == action_id => hook.as_deref(),
                        _ => None,
                    })
            });
        if let Some(hook) = contributed_hook
            && summary.supports_hook(hook)
        {
            return Ok(hook.to_owned());
        }

        if has_region && summary.supports_hook(HOOK_IMAGE_REGION_ACTION) {
            return Ok(HOOK_IMAGE_REGION_ACTION.to_owned());
        }
        if summary.supports_hook(HOOK_IMAGE_ACTION) {
            return Ok(HOOK_IMAGE_ACTION.to_owned());
        }
        if summary.supports_hook(HOOK_PHOTON_ACTION) {
            return Ok(HOOK_PHOTON_ACTION.to_owned());
        }
        if let Some(first) = summary.hooks.first() {
            return Ok(first.clone());
        }
        Err(format!(
            "plugin '{}' declares no executable hooks",
            summary.id
        ))
    }

    /// Start a generalized plugin action job.
    ///
    /// When `request.region` is present, a PNG snapshot crop is prepared from `snapshot` and
    /// passed together with normalized geometry. Whole-image actions omit snapshot/geometry and
    /// receive document metadata (plus filesystem path when `!materials.virtual_entry`).
    pub fn start_action_job(
        &mut self,
        request: &ViewerPluginActionRequest,
        materials: &PluginActionMaterials,
        snapshot: Option<&dyn RegionSnapshotSource>,
        source_file_path: Option<&Path>,
        content_generation: u64,
    ) -> Result<String, String> {
        self.ensure_discovered(false, None);
        let clean = request.sanitized();
        if clean.plugin_id.is_empty() {
            return Err("plugin_id must not be empty".to_owned());
        }

        let plugin = self
            .find_plugin(&clean.plugin_id)
            .ok_or_else(|| self.rejection_message(&clean.plugin_id))?;
        let hook = Self::resolve_action_hook(
            &plugin.summary,
            clean.hook.as_deref(),
            &clean.action_id,
            clean.panel_id.as_deref(),
            clean.region.is_some(),
        )?;
        let resolved_plugin_id = plugin.summary.id.clone();
        let spec = plugin.spec.clone();
        let panel_id = clean.panel_id.clone();
        let panel_unique_id = panel_id
            .as_deref()
            .map(|pid| plugin_contrib_id(&resolved_plugin_id, pid));

        if let Some(region) = &clean.region
            && region.is_degenerate()
        {
            return Err("region selection is empty".to_owned());
        }

        self.cancel_active();

        self.next_job += 1;
        self.latest_generation = self.next_job;
        let job_id = format!("plugin-job-{}", self.next_job);

        let snapshot_descriptor = if let Some(region) = &clean.region {
            let source = snapshot
                .ok_or_else(|| "snapshot source unavailable for region action".to_owned())?;
            let (width, height, pixels) =
                source.crop_to_png(region.x, region.y, region.width, region.height)?;
            let snapshot_path = self.write_snapshot(&job_id, width, height, &pixels)?;
            Some(materials.snapshot(RegionSnapshotDescriptor {
                path: snapshot_path,
                format: "png".to_owned(),
                width,
                height,
                checksum: Some(png_checksum(&pixels)),
                source: None,
            }))
        } else {
            None
        };

        let region_id = if clean.region.is_some() {
            Some(
                clean
                    .target_region_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("region-{}", self.next_job)),
            )
        } else {
            clean.target_region_id.clone()
        };

        let mut merged_params = self.default_params(&resolved_plugin_id);
        let user_cfg = fw_shell::plugin::load_plugins_user_config(None);
        for (k, v) in user_cfg.params_for(&resolved_plugin_id) {
            if merged_params.contains_key(&k) {
                merged_params.insert(k, v);
            }
        }
        for (k, v) in &clean.params {
            merged_params.insert(k.clone(), v.clone());
        }
        let params = serde_json::to_value(&merged_params).unwrap_or_default();

        let allow_file_path = !materials.virtual_entry
            && source_file_path.is_some_and(Self::file_path_capability_allowed);
        let granted_capabilities: Vec<String> = VIEWER_HOST_CAPABILITIES
            .iter()
            .filter(|cap| **cap != CAP_FILE_PATH || allow_file_path)
            .map(|c| (*c).to_owned())
            .collect();
        let file_paths = if allow_file_path {
            source_file_path
                .map(|p| vec![p.to_path_buf()])
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let context = PluginActionContext {
            file_paths,
            selection_count: usize::from(!materials.document_id.is_empty()),
            document_meta: if materials.document_id.is_empty() {
                None
            } else {
                Some(PluginDocumentMeta {
                    document_id: Some(materials.document_id.clone()),
                    title: materials.title.clone(),
                    format: materials.format.clone(),
                    width: materials.width,
                    height: materials.height,
                    page_index: Some(materials.page_index),
                    page_count: Some(materials.page_count),
                    ..PluginDocumentMeta::default()
                })
            },
            snapshot: snapshot_descriptor,
            geometry: materials.geometry(),
            operation: None,
        };

        let plugin_req = PluginRequest::InvokeAction {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: job_id.clone(),
            hook,
            app: PluginTargetApp::Viewer,
            action_id: clean.action_id.clone(),
            panel_id: panel_id.clone(),
            granted_capabilities,
            params,
            context: Box::new(context),
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let (tick_tx, tick_rx) = tokio::sync::mpsc::channel(64);
        let worker_cancel = Arc::clone(&cancel);
        let (generation, preview) = (self.next_job, clean.preview);
        let timeout = self.job_timeout;
        let worker_job_id = job_id.clone();
        let worker_plugin_id = resolved_plugin_id.clone();
        let worker_action_id = clean.action_id.clone();
        let worker_panel_id = panel_id.clone();
        let worker_panel_unique_id = panel_unique_id.clone();
        let worker_region_id = region_id.clone();

        let (keep_warm, idle_shutdown_ms, memory_hint_mib) = self
            .registry
            .as_ref()
            .and_then(|r| r.iter().find(|p| p.summary.id == resolved_plugin_id))
            .map(|p| (p.keep_warm, p.idle_shutdown_ms, p.memory_hint_mib))
            .unwrap_or((true, 300_000, 512));
        let warm_pool = self.warm_pool.clone();
        let spawn = std::thread::Builder::new()
            .name("photon-plugin-job".to_owned())
            .spawn(move || {
                let mut spec = spec;
                spec.timeout = timeout;
                let make_finished = |outcome: JobOutcome| PluginTick::Finished {
                    job_id: worker_job_id.clone(),
                    plugin_id: worker_plugin_id.clone(),
                    action_id: worker_action_id.clone(),
                    panel_id: worker_panel_id.clone(),
                    panel_unique_id: worker_panel_unique_id.clone(),
                    region_id: worker_region_id.clone(),
                    preview,
                    generation,
                    content_generation,
                    outcome,
                };
                if worker_cancel.load(Ordering::Relaxed) {
                    let _ = tick_tx.try_send(make_finished(JobOutcome::Cancelled));
                    return;
                }
                let tick_progress = tick_tx.clone();
                let progress_job = worker_job_id.clone();
                let progress_plugin = worker_plugin_id.clone();
                let progress_panel = worker_panel_unique_id.clone();
                let progress_sink = move |progress: JobProgress| {
                    let _ = tick_progress.try_send(PluginTick::Progress {
                        job_id: progress_job.clone(),
                        plugin_id: progress_plugin.clone(),
                        panel_unique_id: progress_panel.clone(),
                        progress,
                    });
                };
                let job_cancel = Arc::clone(&worker_cancel);
                let outcome = warm_pool.execute_job(
                    &worker_plugin_id,
                    &spec,
                    &plugin_req,
                    keep_warm,
                    idle_shutdown_ms,
                    memory_hint_mib,
                    Some(&job_cancel),
                    progress_sink,
                );
                let mapped = match outcome {
                    PluginActionOutcome::ActionResult(result) => JobOutcome::ActionResult(result),
                    PluginActionOutcome::RegionResult(region_res) => {
                        JobOutcome::ActionResult(Box::new(PluginActionResult {
                            region_result: Some(*region_res),
                            ..PluginActionResult::default()
                        }))
                    }
                    PluginActionOutcome::Failed { code, message } => {
                        JobOutcome::Failed { code, message }
                    }
                    PluginActionOutcome::Cancelled => JobOutcome::Cancelled,
                };
                let _ = tick_tx.try_send(make_finished(mapped));
            });
        if let Err(err) = spawn {
            return Err(format!("failed to start plugin worker: {err}"));
        }

        if let Some(region) = &clean.region {
            self.last_region = Some((region.x, region.y, region.width, region.height));
        }
        self.active = Some(ActiveJob {
            job_id: job_id.clone(),
            plugin_id: resolved_plugin_id,
            action_id: clean.action_id,
            panel_id,
            panel_unique_id,
            region_id,
            generation,
            content_generation,
            preview,
            started: Instant::now(),
            cancel: Arc::clone(&cancel),
            tick: tick_rx,
        });
        self.cancel = cancel;
        self.last_error = None;
        Ok(job_id)
    }

    fn write_snapshot(&self, job_id: &str, w: u32, h: u32, png: &[u8]) -> Result<PathBuf, String> {
        if png.len() as u64 > self.snapshot_budget {
            return Err(format!(
                "snapshot is {} KiB, exceeding the {} KiB budget",
                png.len() / 1024,
                self.snapshot_budget / 1024
            ));
        }
        let dir = self.snapshot_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        if w > MAX_SNAPSHOT_EDGE || h > MAX_SNAPSHOT_EDGE {
            return Err(format!(
                "snapshot {w}x{h} exceeds the {MAX_SNAPSHOT_EDGE} px edge budget"
            ));
        }
        self.prune_snapshots(&dir);
        let path = dir.join(format!("{job_id}.png"));
        let tmp = dir.join(format!("{job_id}.png.tmp"));
        {
            let mut file =
                std::fs::File::create(&tmp).map_err(|e| format!("cannot write snapshot: {e}"))?;
            file.write_all(png)
                .and_then(|()| file.sync_all())
                .map_err(|e| format!("cannot flush snapshot: {e}"))?;
        }
        std::fs::rename(&tmp, &path).map_err(|e| format!("cannot publish snapshot: {e}"))?;
        Ok(path)
    }

    fn snapshot_dir(&self) -> PathBuf {
        self.snapshot_root.join("plugin-snapshots")
    }

    fn prune_snapshots(&self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > SNAPSHOT_RETENTION);
            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Evict any idle keep-warm plugin workers whose `idle_shutdown_ms` has elapsed.
    pub fn reap_idle_workers(&self) -> usize {
        self.warm_pool.reap_idle_workers()
    }

    /// Pre-warm a plugin's worker and model in the background without blocking UI or active jobs.
    pub fn warmup_plugin(
        &mut self,
        plugin_id: &str,
        panel_id: Option<String>,
        profile: Option<&str>,
    ) -> Result<String, String> {
        self.ensure_discovered(false, profile);
        let resolved = self
            .registry
            .as_ref()
            .and_then(|r| r.iter().find(|p| p.summary.id == plugin_id))
            .cloned()
            .ok_or_else(|| format!("plugin '{plugin_id}' is not installed"))?;
        if !resolved.summary.available {
            return Err(format!("plugin '{plugin_id}' is unavailable"));
        }
        if !resolved.keep_warm || self.active.is_some() {
            return Ok(String::new());
        }
        self.next_job += 1;
        let job_id = format!("warmup-{}", self.next_job);
        let mut merged_params = self.default_params(plugin_id);
        let user_cfg = fw_shell::plugin::load_plugins_user_config(None);
        for (k, v) in user_cfg.params_for(plugin_id) {
            if merged_params.contains_key(&k) {
                merged_params.insert(k, v);
            }
        }
        let params = serde_json::to_value(&merged_params).unwrap_or_default();
        let req = PluginRequest::Warmup {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: job_id.clone(),
            panel_id,
            granted_capabilities: resolved.summary.granted_capabilities.clone(),
            params,
        };
        let warm_pool = self.warm_pool.clone();
        let plugin_id_owned = plugin_id.to_owned();
        let mut spec = resolved.spec;
        spec.timeout = self.job_timeout;
        std::thread::Builder::new()
            .name("photon-plugin-warmup".to_owned())
            .spawn(move || {
                let _ = warm_pool.execute_job(
                    &plugin_id_owned,
                    &spec,
                    &req,
                    resolved.keep_warm,
                    resolved.idle_shutdown_ms,
                    resolved.memory_hint_mib,
                    None,
                    |_| {},
                );
            })
            .map_err(|e| format!("failed to spawn warmup thread: {e}"))?;
        Ok(job_id)
    }

    /// Non-blocking event read. Returns at most one tick per call; when the tick is terminal the
    /// active slot is released before returning.
    pub fn tick(&mut self) -> Option<PluginTick> {
        let active = self.active.take()?;
        let ActiveJob {
            job_id,
            plugin_id,
            action_id,
            panel_id,
            panel_unique_id,
            region_id,
            generation,
            content_generation,
            preview,
            started,
            cancel,
            mut tick,
        } = active;
        match tick.try_recv() {
            Ok(PluginTick::Progress {
                job_id: _,
                plugin_id: tick_plugin_id,
                panel_unique_id: tick_panel_unique_id,
                progress,
            }) => {
                self.active = Some(ActiveJob {
                    job_id: job_id.clone(),
                    plugin_id: plugin_id.clone(),
                    action_id,
                    panel_id,
                    panel_unique_id: panel_unique_id.clone(),
                    region_id,
                    generation,
                    content_generation,
                    preview,
                    started,
                    cancel,
                    tick,
                });
                Some(PluginTick::Progress {
                    job_id,
                    plugin_id: if tick_plugin_id.is_empty() {
                        plugin_id
                    } else {
                        tick_plugin_id
                    },
                    panel_unique_id: tick_panel_unique_id.or(panel_unique_id),
                    progress,
                })
            }
            Ok(PluginTick::Finished {
                plugin_id: finished_plugin_id,
                action_id: finished_action_id,
                panel_id: finished_panel_id,
                panel_unique_id: finished_panel_unique_id,
                region_id: finished_region_id,
                preview: finished_preview,
                generation: finished_generation,
                content_generation: finished_content_generation,
                outcome,
                ..
            }) => Some(PluginTick::Finished {
                job_id,
                plugin_id: if finished_plugin_id.is_empty() {
                    plugin_id
                } else {
                    finished_plugin_id
                },
                action_id: if finished_action_id.is_empty() {
                    action_id
                } else {
                    finished_action_id
                },
                panel_id: finished_panel_id.or(panel_id),
                panel_unique_id: finished_panel_unique_id.or(panel_unique_id),
                region_id: finished_region_id.or(region_id),
                preview: finished_preview || preview,
                generation: finished_generation.max(generation),
                content_generation: finished_content_generation.max(content_generation),
                outcome,
            }),
            Err(TryRecvError::Empty) => {
                self.active = Some(ActiveJob {
                    job_id,
                    plugin_id,
                    action_id,
                    panel_id,
                    panel_unique_id,
                    region_id,
                    generation,
                    content_generation,
                    preview,
                    started,
                    cancel,
                    tick,
                });
                None
            }
            Err(TryRecvError::Disconnected) => Some(PluginTick::Finished {
                job_id,
                plugin_id,
                action_id,
                panel_id,
                panel_unique_id,
                region_id,
                preview,
                generation,
                content_generation,
                outcome: JobOutcome::Failed {
                    code: "child_exited".to_owned(),
                    message: "plugin worker stopped without a result".to_owned(),
                },
            }),
        }
    }

    /// Await the next tick from the active job. Returns `None` when no job is active or the
    /// worker channel closed; the caller then stops forwarding (no idle polling).
    pub async fn wait(&mut self) -> Option<PluginTick> {
        let active = self.active.as_mut()?;
        let tick = active.tick.recv().await?;
        let terminal = matches!(tick, PluginTick::Finished { .. });
        if !terminal {
            return Some(tick);
        }
        let ActiveJob {
            job_id,
            plugin_id,
            action_id,
            panel_id,
            panel_unique_id,
            region_id,
            generation,
            content_generation,
            preview,
            ..
        } = self.active.take()?;
        Some(match tick {
            PluginTick::Finished {
                plugin_id: tick_plugin,
                action_id: tick_action,
                panel_id: tick_panel,
                panel_unique_id: tick_panel_unique,
                region_id: tick_region,
                preview: tick_preview,
                generation: tick_gen,
                content_generation: tick_content,
                outcome,
                ..
            } => PluginTick::Finished {
                job_id,
                plugin_id: if tick_plugin.is_empty() {
                    plugin_id
                } else {
                    tick_plugin
                },
                action_id: if tick_action.is_empty() {
                    action_id
                } else {
                    tick_action
                },
                panel_id: tick_panel.or(panel_id),
                panel_unique_id: tick_panel_unique.or(panel_unique_id),
                region_id: tick_region.or(region_id),
                preview: tick_preview || preview,
                generation: tick_gen.max(generation),
                content_generation: tick_content.max(content_generation),
                outcome,
            },
            other => other,
        })
    }

    /// Request cancellation (`job_id` mismatch is a no-op).
    pub fn cancel(&mut self, job_id: Option<&str>) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        if let Some(id) = job_id
            && id != active.job_id
        {
            return false;
        }
        active.cancel.store(true, Ordering::Relaxed);
        true
    }

    pub fn cancel_active(&mut self) {
        if let Some(active) = &self.active {
            active.cancel.store(true, Ordering::Relaxed);
        }
        self.active = None;
    }

    /// Clear any in-flight job and last region selection (image change / shutdown).
    pub fn reset_for_image_change(&mut self) {
        self.cancel_active();
        self.last_region = None;
    }

    /// Highest job generation issued by this host.
    pub fn latest_generation(&self) -> u64 {
        self.latest_generation
    }

    pub fn last_region(&self) -> Option<(f32, f32, f32, f32)> {
        self.last_region
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.active
            .as_ref()
            .map_or(0, |a| a.started.elapsed().as_millis())
    }

    /// Arm or disarm the canvas region tool for a sidebar panel (`unique_id = "plugin:<id>:<panel>"`).
    /// Disarming cancels any in-flight job.
    pub fn set_panel_tool(&mut self, panel_unique_id: Option<String>, state: &mut RegionToolState) {
        match panel_unique_id {
            Some(unique_id) if !unique_id.trim().is_empty() => {
                *state = RegionToolState::Armed {
                    panel_unique_id: unique_id,
                };
            }
            _ => {
                self.cancel_active();
                *state = RegionToolState::Inactive;
            }
        }
    }

    /// Capabilities granted by Viewer host.
    pub fn granted_capabilities() -> Vec<String> {
        VIEWER_HOST_CAPABILITIES
            .iter()
            .map(|c| (*c).to_owned())
            .collect()
    }

    /// Attach default parameter values from a plugin manifest.
    pub fn default_params(&self, plugin_id: &str) -> BTreeMap<String, serde_json::Value> {
        let mut params = BTreeMap::new();
        if let Some(registry) = &self.registry
            && let Some(plugin) = registry.iter().find(|p| p.summary.id == plugin_id)
        {
            for param in &plugin.summary.params {
                if let Some(default) = &param.default {
                    params.insert(param.key.clone(), default.clone());
                }
            }
        }
        params
    }

    /// Capability check helper: does this host grant `cap`?
    pub fn grants(cap: &str) -> bool {
        VIEWER_HOST_CAPABILITIES.contains(&cap)
    }

    /// Whether a regular file path may be handed to plugins (virtual entries are rejected).
    pub fn file_path_capability_allowed(path: &Path) -> bool {
        !path.to_string_lossy().contains("://") && Self::grants(CAP_FILE_PATH)
    }

    /// Geometry helper shared with tests.
    pub fn source_rect(region: &ViewerRegionSelection) -> SourceRect {
        SourceRect {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        }
    }
}

fn png_checksum(png: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in png {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

/// One decoded level of a tiled page: `(width, height, RGBA8)`.
pub type SnapshotLevel = (u32, u32, Arc<Vec<u8>>);

/// Snapshot source backed by a decoded frame or mip pyramid.
pub struct FrameSnapshotSource {
    levels: Vec<SnapshotLevel>,
}

impl FrameSnapshotSource {
    pub fn new(
        width: u32,
        height: u32,
        rgba8: Arc<Vec<u8>>,
        pyramid: Option<Vec<SnapshotLevel>>,
    ) -> Self {
        let mut levels = vec![(width, height, rgba8)];
        if let Some(pyramid) = pyramid {
            levels.extend(pyramid.into_iter().skip(1));
        }
        Self { levels }
    }

    fn level_for(&self, w: f32) -> &SnapshotLevel {
        for level in &self.levels {
            let crop_edge = (w * level.0 as f32).ceil() as u64;
            if crop_edge <= u64::from(MAX_SNAPSHOT_EDGE) {
                return level;
            }
        }
        self.levels.last().expect("at least one level")
    }
}

impl RegionSnapshotSource for FrameSnapshotSource {
    fn crop_to_png(&self, x: f32, y: f32, w: f32, h: f32) -> Result<(u32, u32, Vec<u8>), String> {
        let (width, height, rgba8) = self.level_for(w);
        let (cw, ch, pixels) = crop_rgba8(*width, *height, rgba8, x, y, w, h)?;
        let png = encode_region_png(cw, ch, &pixels)?;
        Ok((cw, ch, png))
    }
}

/// Process-free snapshot source used by tests and headless verification.
pub struct BufferSnapshotSource {
    pub width: u32,
    pub height: u32,
    pub rgba8: Arc<Vec<u8>>,
}

impl RegionSnapshotSource for BufferSnapshotSource {
    fn crop_to_png(&self, x: f32, y: f32, w: f32, h: f32) -> Result<(u32, u32, Vec<u8>), String> {
        let (cw, ch, pixels) = crop_rgba8(self.width, self.height, &self.rgba8, x, y, w, h)?;
        let png = encode_region_png(cw, ch, &pixels)?;
        Ok((cw, ch, png))
    }
}

/// Convert a decoded buffer to a `RegionSnapshotSource`.
pub fn full_frame_snapshot(
    width: u32,
    height: u32,
    rgba8: Arc<Vec<u8>>,
) -> Box<dyn RegionSnapshotSource> {
    Box::new(BufferSnapshotSource {
        width,
        height,
        rgba8,
    })
}

/// Lock helper that survives poisoning.
pub fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Hook used for whole-image actions.
pub fn image_action_hook() -> PluginHook {
    PluginHook::ImageAction
}

#[cfg(test)]
pub(crate) static PLUGIN_DIRS_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_plugin_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../scripts/fixtures/plugins")
    }

    fn solid_image(w: u32, h: u32) -> Arc<Vec<u8>> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                px[i] = (x % 251) as u8;
                px[i + 1] = (y % 253) as u8;
                px[i + 2] = 64;
                px[i + 3] = 255;
            }
        }
        Arc::new(px)
    }

    fn action_request(plugin_id: &str, action_id: &str) -> ViewerPluginActionRequest {
        ViewerPluginActionRequest {
            plugin_id: plugin_id.to_owned(),
            action_id: action_id.to_owned(),
            hook: Some(HOOK_IMAGE_REGION_ACTION.to_owned()),
            panel_id: Some("ocr_translate".to_owned()),
            params: BTreeMap::from([("mode".to_owned(), serde_json::json!("translate"))]),
            region: Some(ViewerRegionSelection {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
                layout: "single".to_owned(),
                canvas_x: 0.0,
                canvas_y: 0.0,
                canvas_width: 0.0,
                canvas_height: 0.0,
            }),
            target_region_id: None,
            preview: false,
        }
    }

    fn materials(req: &ViewerPluginActionRequest) -> PluginActionMaterials {
        PluginActionMaterials {
            request: req.clone(),
            document_id: "file:/tmp/page.png".to_owned(),
            title: Some("page.png".to_owned()),
            format: Some("PNG".to_owned()),
            width: Some(64),
            height: Some(64),
            page_index: 0,
            page_count: 1,
            orientation_applied: true,
            virtual_entry: false,
        }
    }

    #[cfg(unix)]
    fn run_to_end(host: &mut PluginHost, limit: Duration) -> Vec<PluginTick> {
        let start = Instant::now();
        let mut ticks = Vec::new();
        while start.elapsed() < limit {
            if let Some(tick) = host.tick() {
                let finished = matches!(tick, PluginTick::Finished { .. });
                ticks.push(tick);
                if finished {
                    return ticks;
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        ticks
    }

    #[test]
    fn boot_registry_is_none_and_discovery_is_lazy() {
        let host = PluginHost::new(std::env::temp_dir());
        assert!(!host.is_discovered());
        assert!(host.catalog().is_none());
        assert_eq!(host.discovered_count(), 0);
        assert!(!host.has_active_job());
    }

    #[test]
    fn crop_is_pixel_exact_and_bounded() {
        let rgba = solid_image(16, 8);
        let (w, h, out) = crop_rgba8(16, 8, &rgba, 0.5, 0.0, 0.5, 1.0).unwrap();
        assert_eq!((w, h), (8, 8));
        let src_idx = (8 * 4) as usize;
        assert_eq!(&out[..4], &rgba[src_idx..src_idx + 4]);
        assert!(crop_rgba8(0, 0, &rgba, 0.0, 0.0, 1.0, 1.0).is_err());
        assert!(crop_rgba8(16, 8, &rgba[..4], 0.0, 0.0, 1.0, 1.0).is_err());
    }

    #[test]
    fn discovery_reads_fixture_and_filters_to_viewer() {
        let _guard = PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_xdg = std::env::var_os("XDG_DATA_HOME");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", "/nonexistent/photon-xdg-data");
            std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir());
        }
        let mut host = PluginHost::new(std::env::temp_dir());
        host.ensure_discovered(true, Some("dev"));
        match prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_DATA_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_DATA_HOME") },
        }
        let catalog = host.catalog().expect("catalog");
        assert!(!catalog.plugins.is_empty());
        let plugin = catalog
            .find("photon.ocr-translate")
            .expect("ocr-translate fixture");
        assert!(plugin.supports_app(PluginTargetApp::Viewer));
        assert!(PluginHost::grants(fw_protocol::plugin::CAP_REGION_SNAPSHOT));
        assert!(catalog.rejected.is_empty(), "{:?}", catalog.rejected);
    }

    #[cfg(unix)]
    #[test]
    fn action_job_runs_fixture_end_to_end() {
        let _guard = PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut host = PluginHost::new(std::env::temp_dir().join("photon-plugin-test-e2e"));
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir()) };
        host.ensure_discovered(true, Some("dev"));
        let req = action_request("photon.ocr-translate", "run_ocr_translate");
        let snapshot = BufferSnapshotSource {
            width: 64,
            height: 64,
            rgba8: solid_image(64, 64),
        };
        let mats = materials(&req);
        let job = host
            .start_action_job(
                &req,
                &mats,
                Some(&snapshot),
                Some(Path::new("/tmp/page.png")),
                7,
            )
            .expect("job starts");
        assert!(host.has_active_job());
        let ticks = run_to_end(&mut host, Duration::from_secs(30));
        let mut progress_seen = 0;
        let mut result = None;
        for tick in ticks {
            match tick {
                PluginTick::Progress { .. } => progress_seen += 1,
                PluginTick::Finished { outcome, .. } => result = Some(outcome),
            }
        }
        assert!(progress_seen >= 1, "expected progress events");
        match result.expect("finished") {
            JobOutcome::ActionResult(result) => {
                let reg = result.region_result.expect("region result");
                assert_eq!(reg.ocr_blocks.len(), 1);
                assert_eq!(reg.translations.len(), 1);
            }
            other => panic!("expected ActionResult, got {other:?}"),
        }
        assert!(!host.has_active_job());
        assert!(!job.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn cancel_before_start_and_after_start() {
        let _guard = PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut host = PluginHost::new(std::env::temp_dir().join("photon-plugin-test-cancel"));
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir()) };
        host.ensure_discovered(true, Some("dev"));
        assert!(!host.cancel(None));
        let req = action_request("photon.ocr-translate", "run_ocr_translate");
        let snapshot = BufferSnapshotSource {
            width: 32,
            height: 32,
            rgba8: solid_image(32, 32),
        };
        let mats = materials(&req);
        unsafe { std::env::set_var("PHOTON_FIXTURE_DELAY_MS", "500") };
        host.start_action_job(&req, &mats, Some(&snapshot), None, 1)
            .expect("job starts");
        assert!(!host.cancel(Some("unknown-job")));
        assert!(host.cancel(None));
        unsafe { std::env::remove_var("PHOTON_FIXTURE_DELAY_MS") };
        let ticks = run_to_end(&mut host, Duration::from_secs(10));
        let finished = ticks
            .into_iter()
            .find_map(|t| match t {
                PluginTick::Finished { outcome, .. } => Some(outcome),
                _ => None,
            })
            .expect("terminal tick");
        assert!(matches!(
            finished,
            JobOutcome::Cancelled | JobOutcome::Failed { .. }
        ));
    }

    #[test]
    fn missing_plugin_with_no_directory_is_reported_cleanly() {
        let _guard = PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_xdg = std::env::var_os("XDG_DATA_HOME");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", "/nonexistent/photon-xdg-data");
            std::env::set_var(ENV_PLUGIN_DIRS, "/nonexistent/photon-plugins");
        }
        let mut host = PluginHost::new(std::env::temp_dir());
        host.ensure_discovered(true, Some("dev"));
        let req = action_request("photon.ocr-translate", "run_ocr_translate");
        let snapshot = BufferSnapshotSource {
            width: 8,
            height: 8,
            rgba8: solid_image(8, 8),
        };
        let mats = materials(&req);
        let err = host
            .start_action_job(&req, &mats, Some(&snapshot), None, 1)
            .expect_err("no plugin available");
        match prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_DATA_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_DATA_HOME") },
        }
        assert!(err.contains("no viewer plugin found"));
        assert!(host.catalog().is_some());
    }

    #[test]
    fn frame_snapshot_picks_a_level_inside_the_edge_budget() {
        let base = solid_image(64, 32);
        let half = Arc::new(vec![7u8; 32 * 16 * 4]);
        let source = FrameSnapshotSource::new(
            64,
            32,
            base,
            Some(vec![
                (64, 32, Arc::new(vec![0u8; 64 * 32 * 4])),
                (32, 16, Arc::clone(&half)),
            ]),
        );
        let (w, h, png) = source.crop_to_png(0.0, 0.0, 0.5, 0.5).expect("crop");
        assert_eq!((w, h), (32, 16));
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

        let wide = FrameSnapshotSource {
            levels: vec![
                (MAX_SNAPSHOT_EDGE + 1, 16, Arc::new(Vec::new())),
                (16, 8, Arc::new(vec![0u8; 16 * 8 * 4])),
            ],
        };
        let chosen = wide.level_for(1.0);
        assert_eq!(chosen.0, 16);
        let (w, h, _) = wide.crop_to_png(0.0, 0.0, 1.0, 1.0).expect("crop");
        assert_eq!((w, h), (16, 8));
    }

    #[test]
    fn virtual_entries_never_receive_a_file_path() {
        assert!(!PluginHost::file_path_capability_allowed(Path::new(
            "photon-zip:///tmp/book.cbz#3"
        )));
        assert!(!PluginHost::file_path_capability_allowed(Path::new(
            "photon-pdf:///tmp/book.pdf#2"
        )));
        assert!(PluginHost::file_path_capability_allowed(Path::new(
            "/tmp/page.png"
        )));
    }

    #[test]
    fn tool_arm_and_disarm_reset_state() {
        let mut host = PluginHost::new(std::env::temp_dir());
        let mut state = RegionToolState::Inactive;
        host.set_panel_tool(
            Some("plugin:photon.ocr-translate:ocr_translate".to_owned()),
            &mut state,
        );
        assert!(state.is_capturing());
        host.set_panel_tool(None, &mut state);
        assert!(state.is_inactive());
    }
}
