//! Phase 1/2 plugin host adapter for `ViewerCore` (lazy registry + region job coordinator).
//!
//! Design invariants (see `docs/plans/viewer-plugin-engine-plan.md`):
//! - **Zero boot cost**: [`PluginHost::registry`] is `None` until the first listing. No plugin
//!   directory is scanned, no manifest read and no process spawned at startup.
//! - **Repaint on demand**: workers call the core's `repaint_hook` only on progress/terminal
//!   events; nothing polls per frame.
//! - **Generation guarding**: every job carries `generation` + `content_generation`; results
//!   from superseded jobs or stale images are discarded silently.
//! - **Capability honesty**: archive/PDF virtual entries never receive a fake `file_path`;
//!   region plugins receive a normalized PNG snapshot instead.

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
    CAP_FILE_PATH, HOOK_IMAGE_REGION_ACTION, JobProgress, PLUGIN_SCHEMA_VERSION, PluginHook,
    PluginRequest, RegionGeometry, RegionJobResult, RegionOperation, RegionSnapshotDescriptor,
    SourceRect,
};
use fw_shell::plugin::{
    DEFAULT_CANCEL_GRACE, ENV_PLUGIN_DIRS, PluginJobOutcome, PluginProcess, PluginProcessSpec,
    PluginRegistry,
};
use viewer_protocol::plugin::{
    RegionToolKind, RegionToolState, VIEWER_HOST_CAPABILITIES, ViewerOcrBlock, ViewerPluginCatalog,
    ViewerPluginParam, ViewerPluginSummary, ViewerRegionResult, ViewerRejectedPlugin,
    ViewerTranslation, project_region_result,
};
use viewer_protocol::{MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_EDGE, RegionJobRequest};

/// Snapshot keep-alive window used for `Retry`; files older than this are pruned.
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

/// A discovered plugin that passed validation, kept with its process spec.
#[derive(Debug, Clone)]
pub struct ResolvedPlugin {
    pub summary: ViewerPluginSummary,
    pub spec: PluginProcessSpec,
}

/// Lazy plugin registry + region job coordinator owned by `ViewerCore`.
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
    /// Human-readable last plugin error (cleared on next successful run).
    pub last_error: Option<String>,
}

struct ActiveJob {
    job_id: String,
    region_id: String,
    generation: u64,
    content_generation: u64,
    operation: RegionOperation,
    preview: bool,
    started: Instant,
    cancel: Arc<AtomicBool>,
    /// Single event stream (progress + terminal); nothing polls per frame.
    tick: Receiver<PluginTick>,
}

#[derive(Debug, Clone)]
pub enum JobOutcome {
    Result(Box<RegionJobResult>),
    Failed { code: String, message: String },
    Cancelled,
}

/// Wire result polled by the core `handle_custom` loop.
#[derive(Debug, Clone)]
pub enum PluginTick {
    Progress {
        job_id: String,
        progress: JobProgress,
    },
    Finished {
        job_id: String,
        region_id: String,
        operation: RegionOperation,
        preview: bool,
        /// Monotonic job generation (results from older generations are discarded).
        generation: u64,
        /// Content generation of the image the region was captured from.
        content_generation: u64,
        outcome: JobOutcome,
    },
}

impl PluginHost {
    pub fn new(snapshot_root: PathBuf) -> Self {
        Self {
            snapshot_root,
            snapshot_budget: MAX_SNAPSHOT_BYTES,
            job_timeout: Duration::from_secs(120),
            ..Self::default()
        }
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

    /// Number of live plugin processes (used by zero-impact tests).
    pub fn discovered_count(&self) -> usize {
        self.registry.as_ref().map_or(0, |r| r.len())
    }

    /// Discover plugins (lazy). `refresh` re-reads manifests; cached results otherwise.
    pub fn ensure_discovered(&mut self, refresh: bool, profile: Option<&str>) {
        if self.registry.is_some() && !refresh {
            return;
        }
        let host_caps = VIEWER_HOST_CAPABILITIES
            .iter()
            .map(|c| (*c).to_owned())
            .collect::<Vec<_>>();
        let dirs = match std::env::var(ENV_PLUGIN_DIRS) {
            Ok(raw) => fw_shell::plugin::resolve_plugin_dirs(Some(&raw), profile),
            Err(_) => fw_shell::plugin::resolve_plugin_dirs(None, profile),
        };
        self.dirs = dirs.clone();
        let registry = PluginRegistry::discover(dirs.clone(), &host_caps);

        let user_cfg = fw_shell::plugin::load_plugins_user_config(None);
        let mut resolved = Vec::new();
        let mut summaries = Vec::new();
        for plugin in registry.plugins() {
            let (cap_ok, mut missing) =
                viewer_protocol::plugin::summarize_availability(&plugin.availability);
            let user_enabled = user_cfg.is_enabled(&plugin.manifest.id);
            if !user_enabled {
                missing.push("disabled in Plugins settings".to_owned());
            }
            let available = cap_ok && user_enabled;
            let summary = ViewerPluginSummary {
                id: plugin.manifest.id.clone(),
                name: plugin.manifest.name.clone(),
                version: plugin.manifest.version.clone(),
                available,
                missing_capabilities: missing,
                hooks: plugin.manifest.hooks.clone(),
                operations: plugin.manifest.operations.clone(),
                params: plugin
                    .manifest
                    .params
                    .iter()
                    .map(|param| ViewerPluginParam {
                        key: param.key.clone(),
                        label: param.label.clone(),
                        kind: match param.kind {
                            fw_protocol::plugin::PluginParamKind::Bool => "bool",
                            fw_protocol::plugin::PluginParamKind::Int => "int",
                            fw_protocol::plugin::PluginParamKind::Float => "float",
                            fw_protocol::plugin::PluginParamKind::Enum => "enum",
                            fw_protocol::plugin::PluginParamKind::Color => "color",
                            fw_protocol::plugin::PluginParamKind::Text => "text",
                            fw_protocol::plugin::PluginParamKind::Path => "path",
                            fw_protocol::plugin::PluginParamKind::Language => "language",
                        }
                        .to_owned(),
                        options: param.options.clone(),
                        default: param.default.clone(),
                    })
                    .collect(),
                models: plugin
                    .manifest
                    .models
                    .iter()
                    .map(|m| m.id.clone())
                    .collect(),
            };
            summaries.push(summary.clone());
            resolved.push(ResolvedPlugin {
                summary,
                spec: plugin.process_spec(),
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

    fn find_plugin(&self, id: Option<&str>, operation: RegionOperation) -> Option<&ResolvedPlugin> {
        let registry = self.registry.as_ref()?;
        match id {
            Some(id) => registry.iter().find(|plugin| {
                plugin.summary.available
                    && plugin.summary.id == id
                    && plugin.summary.supports(operation)
            }),
            None => registry
                .iter()
                .find(|plugin| plugin.summary.available && plugin.summary.supports(operation)),
        }
    }

    /// Feedback for a request that cannot start (`region` is `None` when unknown).
    pub fn rejection_message(&self, plugin_id: Option<&str>, operation: RegionOperation) -> String {
        match self.registry.as_ref() {
            None => "plugin discovery has not run yet; send `plugin_list` first".to_owned(),
            Some(registry) if registry.is_empty() => format!(
                "no region plugin found for operation '{}'; searched {}",
                operation.as_str(),
                self.dirs
                    .iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(registry) => {
                let mut notes = Vec::new();
                for plugin in registry {
                    if !plugin.summary.available {
                        notes.push(format!(
                            "{} is incompatible (missing: {})",
                            plugin.summary.id,
                            plugin.summary.missing_capabilities.join(", ")
                        ));
                    } else if !plugin.summary.supports(operation) {
                        notes.push(format!(
                            "{} does not declare operation '{}'",
                            plugin.summary.id,
                            operation.as_str()
                        ));
                    }
                }
                if let Some(id) = plugin_id
                    && !registry.iter().any(|p| p.summary.id == id)
                {
                    notes.push(format!("plugin '{id}' is not installed"));
                }
                if notes.is_empty() {
                    format!(
                        "no region plugin available for operation '{}'",
                        operation.as_str()
                    )
                } else {
                    notes.join("; ")
                }
            }
        }
    }

    /// Start a region job. `materials` carry the normalized geometry assembled by the caller;
    /// the snapshot is rendered from `snapshot` (decoder output already oriented).
    pub fn start_region_job(
        &mut self,
        request: &RegionJobRequest,
        materials: &viewer_protocol::plugin::RegionJobMaterials,
        snapshot: &dyn RegionSnapshotSource,
        content_generation: u64,
    ) -> Result<String, String> {
        self.ensure_discovered(false, None);
        let request = request.sanitized();
        if request.is_degenerate() {
            return Err("region selection is empty".to_owned());
        }
        let operation = request.operation;
        let plugin = self
            .find_plugin(request.plugin_id.as_deref(), operation)
            .ok_or_else(|| self.rejection_message(request.plugin_id.as_deref(), operation))?;
        if !plugin.summary.supports_hook(HOOK_IMAGE_REGION_ACTION) {
            return Err(format!(
                "plugin '{}' does not declare hook {HOOK_IMAGE_REGION_ACTION}",
                plugin.summary.id
            ));
        }
        let resolved_plugin_id = plugin.summary.id.clone();
        let spec = plugin.spec.clone();

        self.cancel_active();

        self.next_job += 1;
        self.latest_generation = self.next_job;
        let job_id = format!("region-job-{}", self.next_job);
        let region_id = request
            .target_region_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("region-{}", self.next_job));

        let (width, height, pixels) =
            snapshot.crop_to_png(request.x, request.y, request.width, request.height)?;
        let snapshot_path = self.write_snapshot(&job_id, width, height, &pixels)?;

        let descriptor = materials.snapshot(RegionSnapshotDescriptor {
            path: snapshot_path,
            format: "png".to_owned(),
            width,
            height,
            checksum: Some(png_checksum(&pixels)),
            source: None,
        });
        let geometry: RegionGeometry = materials.geometry();
        let user_cfg = fw_shell::plugin::load_plugins_user_config(None);
        let mut merged_params = user_cfg.params_for(&resolved_plugin_id);
        for (k, v) in &request.params {
            merged_params.insert(k.clone(), v.clone());
        }
        let params = serde_json::to_value(&merged_params).unwrap_or_default();
        let granted = VIEWER_HOST_CAPABILITIES
            .iter()
            .map(|c| (*c).to_owned())
            .collect();

        let run = PluginRequest::Run {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: job_id.clone(),
            hook: HOOK_IMAGE_REGION_ACTION.to_owned(),
            operation,
            granted_capabilities: granted,
            params,
            snapshot: Box::new(descriptor),
            geometry: Box::new(geometry),
        };

        let cancel = Arc::new(AtomicBool::new(false));
        // Bounded: a chatty plugin can never grow host memory without bound.
        let (tick_tx, tick_rx) = tokio::sync::mpsc::channel(64);
        let worker_cancel = Arc::clone(&cancel);
        let (generation, preview) = (self.next_job, request.preview);
        let timeout = self.job_timeout;
        let worker_job_id = job_id.clone();
        let spawn = std::thread::Builder::new()
            .name("photon-region-job".to_owned())
            .spawn(move || {
                let mut spec = spec;
                spec.timeout = timeout;
                let failed = |code: &str, message: String| PluginTick::Finished {
                    job_id: worker_job_id.clone(),
                    region_id: String::new(),
                    operation,
                    preview,
                    generation,
                    content_generation,
                    outcome: JobOutcome::Failed {
                        code: code.to_owned(),
                        message,
                    },
                };
                match PluginProcess::spawn(&spec) {
                    Ok(mut process) => {
                        if worker_cancel.load(Ordering::Relaxed) {
                            let _ = tick_tx.try_send(PluginTick::Finished {
                                job_id: worker_job_id.clone(),
                                region_id: String::new(),
                                operation,
                                preview,
                                generation,
                                content_generation,
                                outcome: JobOutcome::Cancelled,
                            });
                            return;
                        }
                        let tick_progress = tick_tx.clone();
                        let progress_job = worker_job_id.clone();
                        let progress_sink = move |progress: JobProgress| {
                            // Bounded: a chatty plugin can never block the UI or grow memory.
                            let _ = tick_progress.try_send(PluginTick::Progress {
                                job_id: progress_job.clone(),
                                progress,
                            });
                        };
                        let job_cancel = Arc::clone(&worker_cancel);
                        let monitor = Arc::clone(&worker_cancel);
                        let outcome = process.run_job(&run, Some(&job_cancel), progress_sink);
                        // Cooperative cancel: once the flag flips, give the plugin a grace
                        // window before killing it so in-flight jobs do not leak processes.
                        if monitor.load(Ordering::Relaxed) {
                            let _ = process.terminate(DEFAULT_CANCEL_GRACE);
                        }
                        let mapped = match outcome {
                            PluginJobOutcome::Result(result) => {
                                JobOutcome::Result(Box::new(result))
                            }
                            PluginJobOutcome::Failed { code, message } => {
                                JobOutcome::Failed { code, message }
                            }
                            PluginJobOutcome::Cancelled => JobOutcome::Cancelled,
                        };
                        let _ = tick_tx.try_send(PluginTick::Finished {
                            job_id: worker_job_id,
                            region_id: String::new(),
                            operation,
                            preview,
                            generation,
                            content_generation,
                            outcome: mapped,
                        });
                    }
                    Err(err) => {
                        let _ = tick_tx.try_send(failed(err.code, err.message));
                    }
                }
            });
        if let Err(err) = spawn {
            return Err(format!("failed to start plugin worker: {err}"));
        }

        self.last_region = Some((request.x, request.y, request.width, request.height));
        self.active = Some(ActiveJob {
            job_id: job_id.clone(),
            region_id,
            generation,
            content_generation,
            operation,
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

    /// Non-blocking event read. Returns at most one tick per call; when the tick is terminal the
    /// active slot is released before returning.
    pub fn tick(&mut self) -> Option<PluginTick> {
        let active = self.active.take()?;
        let ActiveJob {
            job_id,
            region_id,
            generation,
            content_generation,
            operation,
            preview,
            started,
            cancel,
            mut tick,
        } = active;
        match tick.try_recv() {
            Ok(PluginTick::Progress {
                job_id: _,
                progress,
            }) => {
                self.active = Some(ActiveJob {
                    job_id: job_id.clone(),
                    region_id,
                    generation,
                    content_generation,
                    operation,
                    preview,
                    started,
                    cancel,
                    tick,
                });
                Some(PluginTick::Progress { job_id, progress })
            }
            Ok(PluginTick::Finished {
                operation: finished_operation,
                preview: finished_preview,
                generation: finished_generation,
                content_generation: finished_content_generation,
                outcome,
                ..
            }) => Some(PluginTick::Finished {
                job_id,
                region_id,
                operation: finished_operation,
                preview: finished_preview,
                generation: finished_generation,
                content_generation: finished_content_generation,
                outcome,
            }),
            Err(TryRecvError::Empty) => {
                self.active = Some(ActiveJob {
                    job_id,
                    region_id,
                    generation,
                    content_generation,
                    operation,
                    preview,
                    started,
                    cancel,
                    tick,
                });
                None
            }
            Err(TryRecvError::Disconnected) => Some(PluginTick::Finished {
                job_id,
                region_id,
                operation,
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
            region_id,
            generation,
            content_generation,
            operation,
            preview,
            ..
        } = self.active.take()?;
        Some(match tick {
            PluginTick::Finished {
                operation: tick_op,
                preview: tick_preview,
                generation: tick_gen,
                content_generation: tick_content,
                outcome,
                ..
            } => PluginTick::Finished {
                job_id,
                region_id,
                operation: if matches!(tick_op, RegionOperation::Ocr)
                    && !matches!(operation, RegionOperation::Ocr)
                {
                    operation
                } else {
                    tick_op
                },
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

    fn cancel_active(&mut self) {
        if let Some(active) = &self.active {
            active.cancel.store(true, Ordering::Relaxed);
        }
        // Detach: the worker observes the flag and exits after the grace window.
        self.active = None;
    }

    /// Clear any in-flight job and committed result (image change / shutdown).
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

    /// Convert a protocol result into Viewer overlay/result state.
    pub fn project(
        &self,
        job_id: &str,
        region_id: &str,
        result: &RegionJobResult,
    ) -> ViewerRegionResult {
        project_region_result(job_id, region_id, result)
    }

    /// Arm or disarm the canvas region tool. Disarming cancels any in-flight job.
    pub fn set_tool(&mut self, tool: Option<RegionToolKind>, state: &mut RegionToolState) {
        match tool {
            Some(kind) => {
                *state = RegionToolState::Armed { tool: kind };
            }
            None => {
                self.cancel_active();
                *state = RegionToolState::Inactive;
            }
        }
    }

    /// Build overlay rows from a result, honoring the operation's toggles.
    pub fn overlay_rows(
        result: &ViewerRegionResult,
        show_ocr: bool,
        show_translation: bool,
    ) -> Vec<ViewerOcrBlock> {
        match result.operation {
            RegionOperation::Translate if !show_ocr => Vec::new(),
            _ if show_ocr || !show_translation => result.ocr_blocks.clone(),
            _ => Vec::new(),
        }
    }

    /// `Copy` text for the sidebar / clipboard: OCR lines and translations joined.
    pub fn copy_text(result: &ViewerRegionResult) -> String {
        let mut parts: Vec<String> = result.ocr_blocks.iter().map(|b| b.text.clone()).collect();
        if !result.translations.is_empty() {
            if !parts.is_empty() {
                parts.push(String::new());
            }
            parts.extend(
                result
                    .translations
                    .iter()
                    .map(|t: &ViewerTranslation| t.translated_text.clone()),
            );
        }
        parts.join("\n")
    }

    /// `inspector_sections` from a whole-image plugin are out of Phase 1 MVP scope; region
    /// results are the only payload consumed for now.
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

    /// Capability check helper for tests: does this host grant `cap`?
    pub fn grants(cap: &str) -> bool {
        VIEWER_HOST_CAPABILITIES.contains(&cap)
    }

    /// Whether a regular file path may be handed to plugins (virtual entries are rejected).
    pub fn file_path_capability_allowed(path: &Path) -> bool {
        !path.to_string_lossy().contains("://") && Self::grants(CAP_FILE_PATH)
    }

    /// Geometry helper shared with tests (keeps `SourceRect` construction in one place).
    pub fn source_rect(request: &RegionJobRequest) -> SourceRect {
        SourceRect {
            x: request.x,
            y: request.y,
            width: request.width,
            height: request.height,
        }
    }
}

fn png_checksum(png: &[u8]) -> String {
    // FNV-1a 64-bit: cheap, deterministic, and dependency-free (diagnostics only).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in png {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

/// Snapshot source backed by a decoded frame.
///
/// One decoded level of a tiled page: `(width, height, RGBA8)`.
pub type SnapshotLevel = (u32, u32, Arc<Vec<u8>>);

/// For tiled (Tier 2) images it crops from the coarsest mip whose longest crop edge still fits
/// `MAX_SNAPSHOT_EDGE`, so OCR gets more detail than the `<=2048 px` overview without ever
/// allocating a full-page RGBA copy.
pub struct FrameSnapshotSource {
    /// Pyramid levels ordered finest → coarsest (`[0]` = full resolution).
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
            // Skip index 0: it duplicates the base texture we already hold.
            levels.extend(pyramid.into_iter().skip(1));
        }
        Self { levels }
    }

    /// Pick the finest level whose selected crop stays inside the snapshot budget.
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

/// Convert a PNG payload to the `(w, h, rgba8)` shape `ActiveDecodedFrame` provides.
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

/// Lock helper that survives poisoning (worker thread panics must not wedge the UI).
pub fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Hook used when the operation is a whole-image action (reserved for Phase 2).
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

    fn request(op: RegionOperation) -> RegionJobRequest {
        RegionJobRequest {
            operation: op,
            plugin_id: None,
            params: BTreeMap::new(),
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
            layout: "single".to_owned(),
            canvas_x: 0.0,
            canvas_y: 0.0,
            canvas_width: 0.0,
            canvas_height: 0.0,
            preview: false,
            target_region_id: None,
        }
    }

    fn materials(req: &RegionJobRequest) -> viewer_protocol::plugin::RegionJobMaterials {
        viewer_protocol::plugin::RegionJobMaterials {
            request: req.clone(),
            document_id: "file:/tmp/page.png".to_owned(),
            page_index: 0,
            orientation_applied: true,
            virtual_entry: false,
        }
    }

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
        // First pixel of the crop must equal source pixel (8, 0).
        let src_idx = (8 * 4) as usize;
        assert_eq!(&out[..4], &rgba[src_idx..src_idx + 4]);
        assert!(crop_rgba8(0, 0, &rgba, 0.0, 0.0, 1.0, 1.0).is_err());
        assert!(crop_rgba8(16, 8, &rgba[..4], 0.0, 0.0, 1.0, 1.0).is_err());
    }

    #[test]
    fn discovery_reads_fixture_and_reports_capabilities() {
        let mut host = PluginHost::new(std::env::temp_dir());
        // SAFETY: single-threaded test process mutation of a test-only env var.
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir()) };
        host.ensure_discovered(true, Some("dev"));
        let catalog = host.catalog().expect("catalog");
        assert!(!catalog.plugins.is_empty());
        let plugin = catalog
            .available_for(RegionOperation::OcrTranslate)
            .expect("fixture");
        assert!(plugin.supports(RegionOperation::Ocr));
        assert!(PluginHost::grants(fw_protocol::plugin::CAP_REGION_SNAPSHOT));
        assert!(catalog.rejected.is_empty(), "{:?}", catalog.rejected);
    }

    #[test]
    fn region_job_runs_fixture_end_to_end() {
        let mut host = PluginHost::new(std::env::temp_dir().join("photon-plugin-test-e2e"));
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir()) };
        host.ensure_discovered(true, Some("dev"));
        let req = request(RegionOperation::OcrTranslate);
        let snapshot = BufferSnapshotSource {
            width: 64,
            height: 64,
            rgba8: solid_image(64, 64),
        };
        let job = host
            .start_region_job(&req, &materials(&req), &snapshot, 7)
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
            JobOutcome::Result(result) => {
                assert_eq!(result.operation, RegionOperation::OcrTranslate);
                assert_eq!(result.ocr_blocks.len(), 1);
                assert_eq!(result.translations.len(), 1);
            }
            other => panic!("expected result, got {other:?}"),
        }
        assert!(!host.has_active_job());
        assert!(!job.is_empty());
    }

    #[test]
    fn cancel_before_start_and_after_start() {
        let mut host = PluginHost::new(std::env::temp_dir().join("photon-plugin-test-cancel"));
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, fixture_plugin_dir()) };
        host.ensure_discovered(true, Some("dev"));
        assert!(!host.cancel(None));
        let req = request(RegionOperation::Ocr);
        let snapshot = BufferSnapshotSource {
            width: 32,
            height: 32,
            rgba8: solid_image(32, 32),
        };
        unsafe { std::env::set_var("PHOTON_FIXTURE_DELAY_MS", "500") };
        host.start_region_job(&req, &materials(&req), &snapshot, 1)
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
        // `PHOTON_PLUGIN_DIRS` is process-global: serialize with the other discovery tests.
        let _guard = super::PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut host = PluginHost::new(std::env::temp_dir());
        unsafe { std::env::set_var(ENV_PLUGIN_DIRS, "/nonexistent/photon-plugins") };
        host.ensure_discovered(true, Some("dev"));
        let req = request(RegionOperation::Ocr);
        let snapshot = BufferSnapshotSource {
            width: 8,
            height: 8,
            rgba8: solid_image(8, 8),
        };
        let err = host
            .start_region_job(&req, &materials(&req), &snapshot, 1)
            .expect_err("no plugin available");
        assert!(err.contains("no region plugin found"));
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
        // Small crops stay on the finest level.
        let (w, h, png) = source.crop_to_png(0.0, 0.0, 0.5, 0.5).expect("crop");
        assert_eq!((w, h), (32, 16));
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

        // A crop whose width would exceed the edge budget falls back to a coarser level.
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
        host.set_tool(Some(RegionToolKind::Ocr), &mut state);
        assert!(state.is_capturing());
        host.set_tool(None, &mut state);
        assert!(state.is_inactive());
    }

    #[test]
    fn copy_text_concatenates_ocr_and_translation() {
        let result = ViewerRegionResult {
            job_id: "j".to_owned(),
            region_id: "r".to_owned(),
            operation: RegionOperation::OcrTranslate,
            ocr_blocks: vec![ViewerOcrBlock {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
                text: "hello".to_owned(),
                confidence: 1.0,
                language: None,
            }],
            translations: vec![ViewerTranslation {
                block_index: 0,
                source_text: "hello".to_owned(),
                translated_text: "xin chào".to_owned(),
                source_language: "en".to_owned(),
                target_language: "vi".to_owned(),
            }],
            source_language: None,
            target_language: None,
        };
        assert_eq!(PluginHost::copy_text(&result), "hello\n\nxin chào");
    }
}
