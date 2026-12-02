//! Out-of-process plugin runtime for L1 orchestration.
//!
//! Phase B+C scope: manifest discovery with strict entrypoint containment,
//! capability negotiation, and a bounded NDJSON process runner with progress
//! forwarding, cooperative cancel, job timeouts, and crash isolation.
//!
//! Nothing in this module touches the filesystem or spawns a process at
//! import/link time; callers opt in explicitly through [`PluginRegistry::discover`]
//! and [`PluginProcess::spawn`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fw_protocol::QuickSlotToken;
use fw_protocol::plugin::{
    CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU, CAP_UI_QUICK_ACTION, CAP_UI_SIDEBAR_PANEL,
    HOOK_PHOTON_ACTION, JobProgress, MAX_PLUGIN_FRAME_BYTES, PLUGIN_API_VERSION,
    PLUGIN_SCHEMA_VERSION, PluginActionContext, PluginActionResult, PluginActionTrigger,
    PluginAvailability, PluginContextMenuSpec, PluginContextTarget, PluginEvent, PluginHook,
    PluginManifest, PluginModelSpec, PluginOptionsMenuKind, PluginOptionsMenuSpec,
    PluginOptionsSurface, PluginParamSpec, PluginQuickActionSpec, PluginRequest,
    PluginSidebarPanelSpec, PluginTargetApp, PluginsUserConfig, RegionJobResult,
};
use fw_storage::{load_json_or_recover, write_json_atomically};
use serde::{Deserialize, Serialize};

/// File name of a plugin manifest inside a plugin directory.
pub const PLUGIN_MANIFEST_FILE: &str = "plugin.json";
/// Environment variable that overrides plugin search directories (path separated).
pub const ENV_PLUGIN_DIRS: &str = "PHOTON_PLUGIN_DIRS";
/// Upper bound for a manifest file read from disk.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// Default grace window between `cancel` and `kill`.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_millis(500);
/// Poll granularity used to observe the cancel flag while a plugin is silent.
const CANCEL_POLL_SLICE: Duration = Duration::from_millis(25);

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// A manifest that failed validation, with a machine-readable reason code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedPlugin {
    /// Manifest path that was inspected.
    pub manifest_path: PathBuf,
    /// Stable reason code (`missing_field`, `invalid_json`, `too_large`, ...).
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

/// A validated plugin with negotiated capability state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredPlugin {
    /// Parsed manifest.
    pub manifest: PluginManifest,
    /// Directory containing the manifest.
    pub dir: PathBuf,
    /// Absolute manifest path.
    pub manifest_path: PathBuf,
    /// Resolved, containment-checked entrypoint.
    pub entrypoint: PathBuf,
    /// Availability after negotiation.
    pub availability: PluginAvailability,
    /// Capabilities the host is willing to grant for this plugin.
    pub granted_capabilities: Vec<String>,
}

impl DiscoveredPlugin {
    /// Plugins declare hooks by string; check for an exact hook match.
    pub fn supports_hook(&self, hook: PluginHook) -> bool {
        self.manifest
            .hooks
            .iter()
            .any(|candidate| candidate == hook.as_str())
    }

    /// Executable spec for this plugin's entrypoint.
    pub fn process_spec(&self) -> PluginProcessSpec {
        PluginProcessSpec {
            program: self.entrypoint.clone(),
            args: Vec::new(),
            current_dir: self.dir.clone(),
            env: BTreeMap::new(),
            timeout: Duration::from_secs(30),
        }
    }
}

/// Discovery result: usable plugins plus rejected manifests, in priority order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginRegistry {
    plugins: Vec<DiscoveredPlugin>,
    rejected: Vec<RejectedPlugin>,
    dirs: Vec<PathBuf>,
}

impl PluginRegistry {
    /// Discover plugins from `dirs` in priority order (first directory wins per id).
    pub fn discover(dirs: Vec<PathBuf>, host_capabilities: &[String]) -> Self {
        let mut plugins: Vec<DiscoveredPlugin> = Vec::new();
        let mut rejected = Vec::new();
        for dir in &dirs {
            let mut entries = scan_manifest_paths(dir);
            entries.sort();
            for manifest_path in entries {
                match load_manifest(&manifest_path, host_capabilities) {
                    Ok(plugin) => {
                        if plugins
                            .iter()
                            .any(|existing| existing.manifest.id == plugin.manifest.id)
                        {
                            rejected.push(RejectedPlugin {
                                manifest_path,
                                code: "duplicate_id".to_owned(),
                                message: format!(
                                    "plugin id '{}' already resolved from a higher-priority directory",
                                    plugin.manifest.id
                                ),
                            });
                        } else {
                            plugins.push(plugin);
                        }
                    }
                    Err(rejected_plugin) => rejected.push(rejected_plugin),
                }
            }
        }
        Self {
            plugins,
            rejected,
            dirs,
        }
    }

    /// Convenience wrapper reading `PHOTON_PLUGIN_DIRS` from the environment.
    ///
    /// This is the only place in the module that reads the environment, and it
    /// runs exclusively when called.
    pub fn discover_from_env(host_capabilities: &[String], profile: Option<&str>) -> Self {
        let env_value = std::env::var(ENV_PLUGIN_DIRS).ok();
        let dirs = resolve_plugin_dirs(env_value.as_deref(), profile);
        Self::discover(dirs, host_capabilities)
    }

    pub fn plugins(&self) -> &[DiscoveredPlugin] {
        &self.plugins
    }

    pub fn rejected(&self) -> &[RejectedPlugin] {
        &self.rejected
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    pub fn find(&self, id: &str) -> Option<&DiscoveredPlugin> {
        self.plugins.iter().find(|plugin| plugin.manifest.id == id)
    }

    /// Plugins that declare `hook`, regardless of availability.
    pub fn for_hook(&self, hook: PluginHook) -> Vec<&DiscoveredPlugin> {
        self.plugins
            .iter()
            .filter(|plugin| plugin.supports_hook(hook))
            .collect()
    }
}

/// Search order: `PHOTON_PLUGIN_DIRS` → user data dir → optional dev data dir.
pub fn resolve_plugin_dirs(env_dirs: Option<&str>, profile: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(raw) = env_dirs {
        for entry in std::env::split_paths(raw) {
            if !entry.as_os_str().is_empty() {
                dirs.push(entry);
            }
        }
    }
    for suffix in profile_suffixes(profile) {
        dirs.push(data_home().join(format!("photon{suffix}")).join("plugins"));
    }
    dirs.dedup();
    dirs
}

fn profile_suffixes(profile: Option<&str>) -> Vec<&'static str> {
    match profile {
        Some("dev") => vec!["-dev", ""],
        Some("prod") | None => vec![""],
        Some(_) => vec![""],
    }
}

fn data_home() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg);
    }
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(".local").join("share");
    }
    std::env::temp_dir()
}

/// Manifest paths directly below `dir` (`<dir>/*/plugin.json`).
fn scan_manifest_paths(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let manifest = entry.path().join(PLUGIN_MANIFEST_FILE);
        if manifest.is_file() {
            paths.push(manifest);
        }
    }
    paths
}

fn load_manifest(
    manifest_path: &Path,
    host_capabilities: &[String],
) -> Result<DiscoveredPlugin, RejectedPlugin> {
    let reject = |code: &str, message: String| RejectedPlugin {
        manifest_path: manifest_path.to_path_buf(),
        code: code.to_owned(),
        message,
    };

    let metadata = std::fs::metadata(manifest_path)
        .map_err(|err| reject("manifest_unreadable", err.to_string()))?;
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(reject(
            "too_large",
            format!(
                "manifest is {} bytes, limit is {MAX_MANIFEST_BYTES}",
                metadata.len()
            ),
        ));
    }
    let text = std::fs::read_to_string(manifest_path)
        .map_err(|err| reject("manifest_unreadable", err.to_string()))?;
    let manifest: PluginManifest =
        serde_json::from_str(&text).map_err(|err| reject("invalid_json", err.to_string()))?;

    validate_manifest(&manifest).map_err(|code| {
        let message = match code {
            "unsupported_api_version" => format!(
                "manifest api_version '{}' is not compatible with '{PLUGIN_API_VERSION}'",
                manifest.api_version
            ),
            "invalid_id" => format!("plugin id '{}' is not a valid identifier", manifest.id),
            "entrypoint_escape" => "entrypoint escapes the plugin directory".to_owned(),
            "entrypoint_missing" => {
                format!("entrypoint '{}' does not exist", manifest.entrypoint)
            }
            other => other.to_owned(),
        };
        reject(code, message)
    })?;

    let dir = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let entrypoint = dir.join(&manifest.entrypoint);
    let (availability, granted_capabilities) = negotiate(&manifest, host_capabilities);

    Ok(DiscoveredPlugin {
        manifest,
        dir,
        manifest_path: manifest_path.to_path_buf(),
        entrypoint,
        availability,
        granted_capabilities,
    })
}

/// Validate a manifest's identity, API version, and entrypoint containment.
pub fn validate_manifest(manifest: &PluginManifest) -> Result<(), &'static str> {
    if manifest.api_version != PLUGIN_API_VERSION {
        return Err("unsupported_api_version");
    }
    if !is_valid_plugin_id(&manifest.id) {
        return Err("invalid_id");
    }
    if !is_contained_relative_path(&manifest.entrypoint) {
        return Err("entrypoint_escape");
    }
    Ok(())
}

/// Plugin ids are lowercase-ish dotted identifiers; no separators or traversal.
pub fn is_valid_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_contained_relative_path(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return false;
    }
    path.components().all(|component| match component {
        Component::Normal(_) | Component::CurDir => true,
        Component::ParentDir | Component::RootDir | Component::Prefix(_) => false,
    }) && path
        .components()
        .any(|component| matches!(component, Component::Normal(_)))
}

/// Capability negotiation: missing `requires` blocks the plugin, missing
/// `optional` only narrows the granted set.
pub fn negotiate(
    manifest: &PluginManifest,
    host_capabilities: &[String],
) -> (PluginAvailability, Vec<String>) {
    let mut granted = Vec::new();
    let mut missing = Vec::new();
    for capability in &manifest.requires {
        if host_capabilities.iter().any(|host| host == capability) {
            granted.push(capability.clone());
        } else {
            missing.push(capability.clone());
        }
    }
    for capability in &manifest.optional {
        if host_capabilities.iter().any(|host| host == capability) && !granted.contains(capability)
        {
            granted.push(capability.clone());
        }
    }
    let availability = if missing.is_empty() {
        PluginAvailability::Available
    } else {
        PluginAvailability::Incompatible { missing }
    };
    (availability, granted)
}

// ---------------------------------------------------------------------------
// Process runner
// ---------------------------------------------------------------------------

/// How to launch a plugin entrypoint.
#[derive(Debug, Clone)]
pub struct PluginProcessSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub current_dir: PathBuf,
    pub env: BTreeMap<String, String>,
    /// Per-job timeout applied by [`PluginProcess::run_job`].
    pub timeout: Duration,
}

impl PluginProcessSpec {
    pub fn for_plugin(plugin: &DiscoveredPlugin) -> Self {
        plugin.process_spec()
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Runtime failure surfaced as a structured code so CLI/MCP/GUI agree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRuntimeError {
    pub code: &'static str,
    pub message: String,
}

impl PluginRuntimeError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PluginRuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PluginRuntimeError {}

/// Terminal outcome of one legacy region plugin job.
#[derive(Debug, Clone, PartialEq)]
pub enum PluginJobOutcome {
    /// Plugin produced a result for this job.
    Result(RegionJobResult),
    /// Plugin reported an error or violated the protocol.
    Failed { code: String, message: String },
    /// Caller set the cancel flag.
    Cancelled,
}

/// Terminal outcome of one generic plugin action or region job.
#[derive(Debug, Clone, PartialEq)]
pub enum PluginActionOutcome {
    ActionResult(Box<PluginActionResult>),
    RegionResult(Box<RegionJobResult>),
    Failed { code: String, message: String },
    Cancelled,
}

enum RawPluginOutcome {
    RegionResult(RegionJobResult),
    ActionResult(Box<PluginActionResult>),
    Failed { code: String, message: String },
    Cancelled,
}

/// Live plugin process with bounded NDJSON stdio.
pub struct PluginProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<EventLine>,
    reader: Option<JoinHandle<()>>,
    pub timeout: Duration,
}

enum EventLine {
    Event(Box<PluginEvent>),
    Error(PluginRuntimeError),
    Eof,
}

impl PluginProcess {
    /// Spawn the plugin entrypoint with piped stdio.
    ///
    /// The reader thread only pushes decoded lines into a bounded channel, so a
    /// chatty plugin cannot grow memory without bound; excess frames are dropped.
    pub fn spawn(spec: &PluginProcessSpec) -> Result<Self, PluginRuntimeError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.current_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        configure_child_lifetime(&mut command);

        let mut child = command.spawn().map_err(|err| {
            PluginRuntimeError::new(
                "spawn_failed",
                format!("failed to spawn {}: {err}", spec.program.display()),
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginRuntimeError::new("spawn_failed", "missing plugin stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginRuntimeError::new("spawn_failed", "missing plugin stdout"))?;

        let (tx, rx) = mpsc::sync_channel::<EventLine>(64);
        let reader = thread::Builder::new()
            .name("photon-plugin-reader".to_owned())
            .spawn(move || read_events(stdout, tx))
            .map_err(|err| {
                PluginRuntimeError::new("spawn_failed", format!("reader thread: {err}"))
            })?;

        Ok(Self {
            child,
            stdin: Some(stdin),
            events: rx,
            reader: Some(reader),
            timeout: spec.timeout,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Send one bounded NDJSON request frame.
    pub fn send(&mut self, request: &PluginRequest) -> Result<(), PluginRuntimeError> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(PluginRuntimeError::new(
                "write_failed",
                "plugin stdin is closed",
            ));
        };
        let encoded = serde_json::to_vec(request)
            .map_err(|err| PluginRuntimeError::new("write_failed", err.to_string()))?;
        if encoded.len() > MAX_PLUGIN_FRAME_BYTES {
            return Err(PluginRuntimeError::new(
                "frame_too_large",
                format!(
                    "request frame is {} bytes, limit is {MAX_PLUGIN_FRAME_BYTES}",
                    encoded.len()
                ),
            ));
        }
        stdin
            .write_all(&encoded)
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|err| PluginRuntimeError::new("write_failed", err.to_string()))
    }

    /// Run one legacy region request to completion, forwarding progress and honoring cancel.
    pub fn run_job<F>(
        &mut self,
        request: &PluginRequest,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> PluginJobOutcome
    where
        F: FnMut(JobProgress),
    {
        match self.run_job_raw(request, cancel, on_progress) {
            RawPluginOutcome::RegionResult(result) => PluginJobOutcome::Result(result),
            RawPluginOutcome::ActionResult(result) => match result.region_result {
                Some(region_result) => PluginJobOutcome::Result(region_result),
                None => PluginJobOutcome::Failed {
                    code: "protocol_violation".to_owned(),
                    message: "plugin returned action_result without region_result for run job"
                        .to_owned(),
                },
            },
            RawPluginOutcome::Failed { code, message } => {
                PluginJobOutcome::Failed { code, message }
            }
            RawPluginOutcome::Cancelled => PluginJobOutcome::Cancelled,
        }
    }

    /// Run any [`PluginRequest`] (`InvokeAction` or `Run`) to completion, forwarding progress and
    /// honoring cooperative cancellation.
    pub fn run_action_job<F>(
        &mut self,
        request: &PluginRequest,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> PluginActionOutcome
    where
        F: FnMut(JobProgress),
    {
        match self.run_job_raw(request, cancel, on_progress) {
            RawPluginOutcome::ActionResult(result) => PluginActionOutcome::ActionResult(result),
            RawPluginOutcome::RegionResult(result) => {
                PluginActionOutcome::RegionResult(Box::new(result))
            }
            RawPluginOutcome::Failed { code, message } => {
                PluginActionOutcome::Failed { code, message }
            }
            RawPluginOutcome::Cancelled => PluginActionOutcome::Cancelled,
        }
    }

    fn run_job_raw<F>(
        &mut self,
        request: &PluginRequest,
        cancel: Option<&AtomicBool>,
        mut on_progress: F,
    ) -> RawPluginOutcome
    where
        F: FnMut(JobProgress),
    {
        if let Err(err) = self.send(request) {
            return RawPluginOutcome::Failed {
                code: err.code.to_owned(),
                message: err.message,
            };
        }
        let deadline = Instant::now() + self.timeout;
        loop {
            if is_cancelled(cancel) {
                return RawPluginOutcome::Cancelled;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return RawPluginOutcome::Failed {
                    code: "job_timeout".to_owned(),
                    message: format!("plugin job exceeded {:?}", self.timeout),
                };
            }
            match self.events.recv_timeout(remaining.min(CANCEL_POLL_SLICE)) {
                Ok(EventLine::Event(event)) => {
                    if event.job_id() != request.job_id() {
                        continue; // stale event from a superseded job
                    }
                    match *event {
                        PluginEvent::Progress { progress, .. } => on_progress(progress),
                        PluginEvent::Result { result, .. } => {
                            return RawPluginOutcome::RegionResult(result);
                        }
                        PluginEvent::ActionResult { result, .. } => {
                            return RawPluginOutcome::ActionResult(result);
                        }
                        PluginEvent::Error { code, message, .. } => {
                            return RawPluginOutcome::Failed { code, message };
                        }
                    }
                }
                Ok(EventLine::Error(err)) => {
                    return RawPluginOutcome::Failed {
                        code: err.code.to_owned(),
                        message: err.message,
                    };
                }
                Ok(EventLine::Eof) => {
                    let code = match self.child.try_wait() {
                        Ok(Some(status)) => format!("child_exited:{status}"),
                        _ => "child_exited".to_owned(),
                    };
                    return RawPluginOutcome::Failed {
                        code: code.clone(),
                        message: "plugin closed stdout before returning a result".to_owned(),
                    };
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return RawPluginOutcome::Failed {
                        code: "child_exited".to_owned(),
                        message: "plugin reader stopped unexpectedly".to_owned(),
                    };
                }
            }
        }
    }

    /// Ask the plugin to stop (close stdin, then escalate to kill after `grace`).
    pub fn terminate(&mut self, grace: Duration) -> Option<std::process::ExitStatus> {
        self.close_stdin();
        let deadline = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.join_reader();
                    return Some(status);
                }
                Ok(None) => {}
                Err(_) => break,
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
        let status = self.child.wait().ok();
        self.join_reader();
        status
    }

    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn join_reader(&mut self) {
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PluginProcess {
    fn drop(&mut self) {
        let _ = self.terminate(DEFAULT_CANCEL_GRACE);
    }
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// Put the child in its own process group (so `terminate` cleans up sub-processes) and
/// kill the child if the host process dies (Linux/Android `PR_SET_PDEATHSIG`).
fn configure_child_lifetime(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                let _ = libc::setpgid(0, 0);
                #[cfg(target_os = "linux")]
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = command;
    }
}

fn read_events(stdout: ChildStdout, tx: SyncSender<EventLine>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => {
                let _ = tx.send(EventLine::Eof);
                return;
            }
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
                    buf.pop();
                }
                if buf.len() > MAX_PLUGIN_FRAME_BYTES {
                    let _ = tx.send(EventLine::Error(PluginRuntimeError::new(
                        "frame_too_large",
                        format!(
                            "plugin emitted {} bytes, limit is {MAX_PLUGIN_FRAME_BYTES}",
                            buf.len()
                        ),
                    )));
                    return;
                }
                if buf.is_empty() {
                    continue;
                }
                let parsed: Result<PluginEvent, _> = serde_json::from_slice(&buf);
                match parsed {
                    Ok(event) => {
                        if event_schema_version(&event) > PLUGIN_SCHEMA_VERSION {
                            let _ = tx.send(EventLine::Error(PluginRuntimeError::new(
                                "protocol_violation",
                                "plugin emitted a newer NDJSON schema version",
                            )));
                            return;
                        }
                        if tx.send(EventLine::Event(Box::new(event))).is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(EventLine::Error(PluginRuntimeError::new(
                            "protocol_violation",
                            format!("plugin emitted invalid NDJSON: {err}"),
                        )));
                        return;
                    }
                }
            }
            Err(err) => {
                let _ = tx.send(EventLine::Error(PluginRuntimeError::new(
                    "read_failed",
                    err.to_string(),
                )));
                return;
            }
        }
    }
}

fn event_schema_version(event: &PluginEvent) -> u32 {
    match event {
        PluginEvent::Progress { schema_version, .. }
        | PluginEvent::Result { schema_version, .. }
        | PluginEvent::ActionResult { schema_version, .. }
        | PluginEvent::Error { schema_version, .. } => *schema_version,
    }
}

/// Shared cancel handle used by host adapters and GUI repaint hooks.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }

    pub fn as_atomic(&self) -> &AtomicBool {
        &self.0
    }
}

/// Serialize a host request for load-balancing call sites that share a mutex
/// guarded process (kept public so adapters do not re-implement framing).
pub fn encode_request(request: &PluginRequest) -> Result<Vec<u8>, PluginRuntimeError> {
    serde_json::to_vec(request)
        .map_err(|err| PluginRuntimeError::new("write_failed", err.to_string()))
}

/// Lock helper that survives a poisoned mutex (a crashed plugin thread must not
/// take the whole host down).
pub fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// Plugin installation, removal, persisted state & AI model downloads
// ---------------------------------------------------------------------------

/// Default user-writable plugin installation directory (`~/.local/share/photon[-dev]/plugins`).
pub fn user_plugin_dir(profile: Option<&str>) -> PathBuf {
    let suffix = match profile {
        Some("dev") => "-dev",
        _ => "",
    };
    data_home().join(format!("photon{suffix}")).join("plugins")
}

/// Persisted user settings path (`plugins_state.json`) shared across Viewer / Manager / Editor.
pub fn resolve_plugins_state_path(profile: Option<&str>) -> PathBuf {
    let suffix = match profile {
        Some("dev") => "-dev",
        _ => "",
    };
    data_home()
        .join(format!("photon{suffix}"))
        .join("plugins_state.json")
}

pub fn load_plugins_user_config(path: Option<&Path>) -> PluginsUserConfig {
    let target = path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| resolve_plugins_state_path(None));
    if !target.is_file() {
        return PluginsUserConfig::default();
    }
    load_json_or_recover(
        &target,
        "plugins_state",
        |c: PluginsUserConfig| (c, false),
        PluginsUserConfig::default,
    )
    .0
}

pub fn save_plugins_user_config(
    cfg: &PluginsUserConfig,
    path: Option<&Path>,
) -> std::io::Result<()> {
    let target = path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| resolve_plugins_state_path(None));
    write_json_atomically(cfg, &target)
}

/// True if `plugin.dir` sits inside `user_plugin_dir(profile)` and can safely be deleted by UI.
pub fn is_removable_user_plugin(plugin: &DiscoveredPlugin, profile: Option<&str>) -> bool {
    let base = user_plugin_dir(profile);
    let Ok(canon_base) = std::fs::canonicalize(&base) else {
        return false;
    };
    let Ok(canon_dir) = std::fs::canonicalize(&plugin.dir) else {
        return false;
    };
    canon_dir != canon_base && canon_dir.starts_with(&canon_base)
}

fn copy_dir_recursive_safe(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("failed to create plugin directory '{}': {e}", dst.display()))?;
    let entries = std::fs::read_dir(src)
        .map_err(|e| format!("failed to read source '{}': {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read directory entry: {e}"))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to inspect '{}': {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            return Err(format!(
                "symlinks are not allowed inside installable plugins ('{}')",
                entry.path().display()
            ));
        }
        let name = entry.file_name();
        let src_path = entry.path();
        let dst_path = dst.join(name);
        if file_type.is_dir() {
            copy_dir_recursive_safe(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("failed to copy '{}': {e}", src_path.display()))?;
            #[cfg(unix)]
            if let Ok(meta) = std::fs::metadata(&src_path) {
                let _ = std::fs::set_permissions(&dst_path, meta.permissions());
            }
        }
    }
    Ok(())
}

/// Install a plugin from a folder (containing `plugin.json`) or direct path to `plugin.json`
/// into `user_plugin_dir(profile)/<plugin.id>`.
pub fn install_plugin_from_path_into(
    src: &Path,
    dest_plugins_root: &Path,
    host_capabilities: &[String],
) -> Result<DiscoveredPlugin, String> {
    let src_dir = if src.is_file() && src.file_name().is_some_and(|n| n == PLUGIN_MANIFEST_FILE) {
        src.parent()
            .ok_or_else(|| "invalid plugin manifest parent directory".to_owned())?
    } else if src.is_dir() {
        src
    } else {
        return Err(format!(
            "'{}' is not a plugin directory containing {PLUGIN_MANIFEST_FILE}",
            src.display()
        ));
    };

    let src_manifest = src_dir.join(PLUGIN_MANIFEST_FILE);
    if !src_manifest.is_file() {
        return Err(format!(
            "missing {PLUGIN_MANIFEST_FILE} in '{}'",
            src_dir.display()
        ));
    }
    let validated = load_manifest(&src_manifest, host_capabilities)
        .map_err(|rej| format!("invalid plugin manifest ({}): {}", rej.code, rej.message))?;

    std::fs::create_dir_all(dest_plugins_root)
        .map_err(|e| format!("cannot create '{}': {e}", dest_plugins_root.display()))?;
    let plugin_id = validated.manifest.id.clone();
    let final_dir = dest_plugins_root.join(&plugin_id);
    let staging_dir =
        dest_plugins_root.join(format!(".install-{}-{}", plugin_id, std::process::id()));
    let _ = std::fs::remove_dir_all(&staging_dir);
    if let Err(err) = copy_dir_recursive_safe(src_dir, &staging_dir) {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(err);
    }
    if final_dir.exists() {
        std::fs::remove_dir_all(&final_dir).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging_dir);
            format!(
                "cannot replace existing plugin '{}': {e}",
                final_dir.display()
            )
        })?;
    }
    std::fs::rename(&staging_dir, &final_dir).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging_dir);
        format!("cannot finalize plugin install: {e}")
    })?;

    load_manifest(&final_dir.join(PLUGIN_MANIFEST_FILE), host_capabilities)
        .map_err(|rej| format!("installed plugin failed reload: {}", rej.message))
}

/// Remove a plugin directory strictly inside `dest_plugins_root`.
pub fn uninstall_plugin_from_root(plugin_id: &str, dest_plugins_root: &Path) -> Result<(), String> {
    if !is_valid_plugin_id(plugin_id) {
        return Err(format!("invalid plugin id '{plugin_id}'"));
    }
    let canon_root = std::fs::canonicalize(dest_plugins_root)
        .map_err(|_| "only user-installed plugins can be removed".to_owned())?;
    let target = canon_root.join(plugin_id);
    if !target.exists() {
        return Err(format!(
            "plugin '{plugin_id}' is not in user plugin directory (external/system plugins cannot be deleted from UI)"
        ));
    }
    let canon_target =
        std::fs::canonicalize(&target).map_err(|e| format!("cannot resolve plugin dir: {e}"))?;
    if canon_target == canon_root || !canon_target.starts_with(&canon_root) {
        return Err("refusing to remove directory outside plugin root".to_owned());
    }
    std::fs::remove_dir_all(&canon_target)
        .map_err(|e| format!("failed to remove plugin '{}': {e}", canon_target.display()))
}

fn sanitized_model_filename(spec: &PluginModelSpec) -> String {
    let raw = if spec.filename.trim().is_empty() {
        spec.id.as_str()
    } else {
        spec.filename.as_str()
    };
    let candidate = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model.bin");
    let cleaned: String = candidate
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "model.bin".to_owned()
    } else {
        cleaned
    }
}

pub fn plugin_model_path(plugin_dir: &Path, spec: &PluginModelSpec) -> PathBuf {
    plugin_dir
        .join("models")
        .join(sanitized_model_filename(spec))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginModelStatus {
    pub spec: PluginModelSpec,
    pub installed: bool,
    pub local_path: PathBuf,
    pub bytes_on_disk: u64,
}

pub fn list_plugin_model_statuses(plugin: &DiscoveredPlugin) -> Vec<PluginModelStatus> {
    plugin
        .manifest
        .models
        .iter()
        .map(|spec| {
            let local_path = plugin_model_path(&plugin.dir, spec);
            let bytes_on_disk = std::fs::metadata(&local_path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .unwrap_or(0);
            let installed = local_path.is_file() && bytes_on_disk > 0;
            PluginModelStatus {
                spec: spec.clone(),
                installed,
                local_path,
                bytes_on_disk,
            }
        })
        .collect()
}

pub fn remove_plugin_model(plugin: &DiscoveredPlugin, model_id: &str) -> Result<(), String> {
    let spec = plugin
        .manifest
        .models
        .iter()
        .find(|m| m.id == model_id)
        .ok_or_else(|| format!("unknown model '{model_id}'"))?;
    let path = plugin_model_path(&plugin.dir, spec);
    if path.is_file() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("failed to remove model file '{}': {e}", path.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ModelDownloadProgress {
    #[default]
    Idle,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Failed(String),
}

/// Download a declared plugin AI model (`file://` or `http://`/`https://`) atomically to `.part`.
pub fn download_plugin_model_blocking(
    plugin_dir: &Path,
    spec: &PluginModelSpec,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let url = spec.url.trim();
    if url.is_empty() {
        return Err(format!(
            "model '{}' does not define a download URL",
            spec.id
        ));
    }
    let models_dir = plugin_dir.join("models");
    std::fs::create_dir_all(&models_dir)
        .map_err(|e| format!("failed to create '{}': {e}", models_dir.display()))?;
    let dest = plugin_model_path(plugin_dir, spec);
    let part = models_dir.join(format!("{}.part", sanitized_model_filename(spec)));
    let _ = std::fs::remove_file(&part);

    if let Some(src_path_str) = url.strip_prefix("file://") {
        let src_path = Path::new(src_path_str);
        let mut src = std::fs::File::open(src_path)
            .map_err(|e| format!("cannot open local model '{}': {e}", src_path.display()))?;
        let total = src.metadata().map(|m| m.len()).unwrap_or(spec.size_bytes);
        let mut out = std::fs::File::create(&part)
            .map_err(|e| format!("cannot create '{}': {e}", part.display()))?;
        let mut buf = [0_u8; 64 * 1024];
        let mut written = 0_u64;
        loop {
            if cancel.load(Ordering::Acquire) {
                drop(out);
                let _ = std::fs::remove_file(&part);
                return Err("download cancelled".to_owned());
            }
            let n = src.read(&mut buf).map_err(|e| format!("read error: {e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("write error: {e}"))?;
            written += n as u64;
            on_progress(written, total.max(written));
        }
        out.sync_all().map_err(|e| format!("sync error: {e}"))?;
    } else if url.starts_with("https://") || url.starts_with("http://") {
        let mut child = {
            #[cfg(windows)]
            {
                let mut cmd = Command::new("powershell");
                cmd.args([
                    "-NoProfile",
                    "-Command",
                    &format!(
                        "Invoke-WebRequest -Uri '{}' -OutFile '{}'",
                        url.replace('\'', "''"),
                        part.to_string_lossy().replace('\'', "''")
                    ),
                ]);
                cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
            }
            #[cfg(not(windows))]
            {
                let mut cmd = Command::new("curl");
                cmd.args([
                    "-f",
                    "-L",
                    "--silent",
                    "--show-error",
                    "-o",
                    &part.to_string_lossy(),
                    url,
                ]);
                cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
            }
        }
        .map_err(|e| format!("failed to launch downloader for model: {e}"))?;

        loop {
            if cancel.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&part);
                return Err("download cancelled".to_owned());
            }
            let written = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            on_progress(written, spec.size_bytes);
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let mut err_buf = String::new();
                        if let Some(mut se) = child.stderr.take() {
                            let _ = se.read_to_string(&mut err_buf);
                        }
                        let _ = std::fs::remove_file(&part);
                        let msg = err_buf.trim();
                        return Err(if msg.is_empty() {
                            format!("model download failed with status {status}")
                        } else {
                            msg.to_owned()
                        });
                    }
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(80)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("download wait error: {e}"));
                }
            }
        }
    } else {
        return Err(format!("unsupported model URL scheme: {url}"));
    }

    std::fs::rename(&part, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cannot finalize model '{}': {e}", dest.display())
    })?;
    Ok(dest)
}

type DownloadProgressMap = Arc<Mutex<BTreeMap<(String, String), ModelDownloadProgress>>>;
type DownloadCancelMap = Arc<Mutex<BTreeMap<(String, String), Arc<AtomicBool>>>>;

/// Shared non-GUI controller powering the unified Settings `Plugins` tab and per-plugin modal
/// across Viewer, Manager, and Editor (`L1 fw-shell`).
pub struct PluginSettingsHost {
    profile: Option<String>,
    host_capabilities: Vec<String>,
    plugins_root: PathBuf,
    state_path: PathBuf,
    user_config: PluginsUserConfig,
    registry: Option<PluginRegistry>,
    downloads: DownloadProgressMap,
    cancels: DownloadCancelMap,
    pub last_notice: Option<String>,
}

impl PluginSettingsHost {
    pub fn new(profile: Option<&str>, host_capabilities: Vec<String>) -> Self {
        let state_path = resolve_plugins_state_path(profile);
        let plugins_root = user_plugin_dir(profile);
        Self {
            profile: profile.map(str::to_owned),
            host_capabilities,
            plugins_root,
            user_config: PluginsUserConfig::default(),
            state_path,
            registry: None,
            downloads: Arc::new(Mutex::new(BTreeMap::new())),
            cancels: Arc::new(Mutex::new(BTreeMap::new())),
            last_notice: None,
        }
    }

    pub fn ensure_discovered(&mut self, refresh: bool) {
        if self.registry.is_some() && !refresh {
            return;
        }
        self.user_config = load_plugins_user_config(Some(&self.state_path));
        let env_value = std::env::var(ENV_PLUGIN_DIRS).ok();
        let dirs = resolve_plugin_dirs(env_value.as_deref(), self.profile.as_deref());
        self.registry = Some(PluginRegistry::discover(dirs, &self.host_capabilities));
    }

    pub fn registry(&self) -> Option<&PluginRegistry> {
        self.registry.as_ref()
    }

    pub fn user_config(&self) -> &PluginsUserConfig {
        &self.user_config
    }

    pub fn is_removable(&self, plugin: &DiscoveredPlugin) -> bool {
        let Ok(canon_base) = std::fs::canonicalize(&self.plugins_root) else {
            return false;
        };
        let Ok(canon_dir) = std::fs::canonicalize(&plugin.dir) else {
            return false;
        };
        canon_dir != canon_base && canon_dir.starts_with(&canon_base)
    }

    pub fn model_statuses(
        &self,
        plugin: &DiscoveredPlugin,
    ) -> Vec<(PluginModelStatus, ModelDownloadProgress)> {
        let statuses = list_plugin_model_statuses(plugin);
        let map = lock_unpoisoned(&self.downloads);
        statuses
            .into_iter()
            .map(|st| {
                let key = (plugin.manifest.id.clone(), st.spec.id.clone());
                let prog = map.get(&key).cloned().unwrap_or_default();
                (st, prog)
            })
            .collect()
    }

    pub fn set_enabled(&mut self, plugin_id: &str, enabled: bool) {
        self.user_config.set_enabled(plugin_id, enabled);
        let _ = save_plugins_user_config(&self.user_config, Some(&self.state_path));
    }

    pub fn save_params(&mut self, plugin_id: &str, params: BTreeMap<String, serde_json::Value>) {
        self.user_config.set_params(plugin_id, params);
        let _ = save_plugins_user_config(&self.user_config, Some(&self.state_path));
    }

    pub fn restore_default_params(&mut self, plugin_id: &str) {
        self.user_config.set_params(plugin_id, BTreeMap::new());
        let _ = save_plugins_user_config(&self.user_config, Some(&self.state_path));
    }

    pub fn install_from_path(&mut self, src: &Path) -> Result<String, String> {
        let plugin =
            install_plugin_from_path_into(src, &self.plugins_root, &self.host_capabilities)?;
        let msg = format!(
            "Installed {} v{}",
            plugin.manifest.name, plugin.manifest.version
        );
        self.last_notice = Some(msg.clone());
        self.ensure_discovered(true);
        Ok(msg)
    }

    pub fn uninstall(&mut self, plugin_id: &str) -> Result<(), String> {
        uninstall_plugin_from_root(plugin_id, &self.plugins_root)?;
        self.last_notice = Some(format!("Removed plugin '{plugin_id}'"));
        self.ensure_discovered(true);
        Ok(())
    }

    pub fn delete_model(&mut self, plugin_id: &str, model_id: &str) -> Result<(), String> {
        let plugin = self
            .registry
            .as_ref()
            .and_then(|r| r.find(plugin_id))
            .cloned()
            .ok_or_else(|| format!("plugin '{plugin_id}' not found"))?;
        remove_plugin_model(&plugin, model_id)?;
        lock_unpoisoned(&self.downloads).remove(&(plugin_id.to_owned(), model_id.to_owned()));
        self.last_notice = Some(format!("Removed model '{model_id}'"));
        Ok(())
    }

    pub fn cancel_model_download(&mut self, plugin_id: &str, model_id: &str) {
        let key = (plugin_id.to_owned(), model_id.to_owned());
        if let Some(flag) = lock_unpoisoned(&self.cancels).get(&key) {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn start_model_download(
        &mut self,
        plugin_id: &str,
        model_id: &str,
        on_update: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        self.ensure_discovered(false);
        let plugin = self
            .registry
            .as_ref()
            .and_then(|r| r.find(plugin_id))
            .ok_or_else(|| format!("plugin '{plugin_id}' not found"))?
            .clone();
        let spec = plugin
            .manifest
            .models
            .iter()
            .find(|m| m.id == model_id)
            .ok_or_else(|| format!("model '{model_id}' not declared"))?
            .clone();
        let key = (plugin_id.to_owned(), model_id.to_owned());
        {
            let mut map = lock_unpoisoned(&self.downloads);
            if matches!(
                map.get(&key),
                Some(ModelDownloadProgress::Downloading { .. })
            ) {
                return Ok(());
            }
            map.insert(
                key.clone(),
                ModelDownloadProgress::Downloading {
                    downloaded_bytes: 0,
                    total_bytes: spec.size_bytes,
                },
            );
        }
        let cancel = Arc::new(AtomicBool::new(false));
        lock_unpoisoned(&self.cancels).insert(key.clone(), Arc::clone(&cancel));

        let downloads = Arc::clone(&self.downloads);
        let cancels = Arc::clone(&self.cancels);
        let plugin_dir = plugin.dir;
        thread::Builder::new()
            .name("photon-plugin-model-dl".to_owned())
            .spawn(move || {
                let res = download_plugin_model_blocking(&plugin_dir, &spec, &cancel, |dl, tot| {
                    lock_unpoisoned(&downloads).insert(
                        key.clone(),
                        ModelDownloadProgress::Downloading {
                            downloaded_bytes: dl,
                            total_bytes: tot,
                        },
                    );
                    on_update();
                });
                lock_unpoisoned(&cancels).remove(&key);
                let mut map = lock_unpoisoned(&downloads);
                match res {
                    Ok(_) => {
                        map.remove(&key);
                    }
                    Err(e) => {
                        if cancel.load(Ordering::Acquire) {
                            map.remove(&key);
                        } else {
                            map.insert(key, ModelDownloadProgress::Failed(e));
                        }
                    }
                }
                on_update();
            })
            .map_err(|e| format!("failed to spawn download thread: {e}"))?;
        Ok(())
    }

    pub fn save_param_pairs(&mut self, plugin_id: &str, pairs: Vec<(String, serde_json::Value)>) {
        let map: BTreeMap<String, serde_json::Value> = pairs.into_iter().collect();
        self.save_params(plugin_id, map);
    }

    pub fn ui_rows(&self) -> (Vec<PluginViewRow>, Option<String>, Option<String>) {
        let Some(registry) = self.registry.as_ref() else {
            return (Vec::new(), None, self.last_notice.clone());
        };
        let mut rows: Vec<PluginViewRow> = registry
            .plugins()
            .iter()
            .map(|plugin| {
                let saved = self.user_config.params_for(&plugin.manifest.id);
                let (compatible, availability_detail) = match &plugin.availability {
                    PluginAvailability::Available => (true, String::new()),
                    PluginAvailability::Incompatible { missing } => {
                        (false, format!("Missing: {}", missing.join(", ")))
                    }
                };
                let runtime_label = match plugin.manifest.model_runtime {
                    fw_protocol::plugin::PluginModelRuntime::Local => "Local AI",
                    fw_protocol::plugin::PluginModelRuntime::Remote => "Remote",
                    fw_protocol::plugin::PluginModelRuntime::Hybrid => "Hybrid",
                }
                .to_owned();
                let models = self
                    .model_statuses(plugin)
                    .into_iter()
                    .map(|(st, prog)| PluginModelViewRow {
                        id: st.spec.id,
                        name: st.spec.name,
                        description: st.spec.description,
                        size_bytes: st.spec.size_bytes,
                        url: st.spec.url,
                        installed: st.installed,
                        bytes_on_disk: st.bytes_on_disk,
                        progress: prog,
                    })
                    .collect();
                let params = plugin
                    .manifest
                    .params
                    .iter()
                    .map(|p| {
                        let def_val = json_scalar_to_string(p.default.as_ref(), p.kind);
                        let cur_val = saved
                            .get(&p.key)
                            .map(|v| json_scalar_to_string(Some(v), p.kind))
                            .unwrap_or_else(|| def_val.clone());
                        PluginParamViewRow {
                            key: p.key.clone(),
                            label: p.label.clone(),
                            kind: match p.kind {
                                fw_protocol::plugin::PluginParamKind::Bool => "bool",
                                fw_protocol::plugin::PluginParamKind::Int => "int",
                                fw_protocol::plugin::PluginParamKind::Float => "float",
                                fw_protocol::plugin::PluginParamKind::Enum => "enum",
                                fw_protocol::plugin::PluginParamKind::Color => "color",
                                fw_protocol::plugin::PluginParamKind::Text => "text",
                                fw_protocol::plugin::PluginParamKind::Path => "path",
                                fw_protocol::plugin::PluginParamKind::Language => "language",
                            },
                            options: p.options.clone(),
                            value: cur_val,
                            default_value: def_val,
                        }
                    })
                    .collect();
                PluginViewRow {
                    id: plugin.manifest.id.clone(),
                    name: plugin.manifest.name.clone(),
                    version: plugin.manifest.version.clone(),
                    description: plugin.manifest.description.clone(),
                    hooks_label: plugin.manifest.hooks.join(", "),
                    runtime_label,
                    compatible,
                    availability_detail,
                    enabled: self.user_config.is_enabled(&plugin.manifest.id),
                    removable: self.is_removable(plugin),
                    install_path: plugin.dir.to_string_lossy().into_owned(),
                    models,
                    params,
                }
            })
            .collect();
        rows.sort_by_key(|a| a.name.to_lowercase());
        let rejected_summary = (!registry.rejected().is_empty()).then(|| {
            format!(
                "{} rejected manifest(s): {}",
                registry.rejected().len(),
                registry.rejected()[0].message
            )
        });
        (rows, rejected_summary, self.last_notice.clone())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginModelViewRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size_bytes: u64,
    pub url: String,
    pub installed: bool,
    pub bytes_on_disk: u64,
    pub progress: ModelDownloadProgress,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginParamViewRow {
    pub key: String,
    pub label: String,
    pub kind: &'static str,
    pub options: Vec<String>,
    pub value: String,
    pub default_value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginViewRow {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub hooks_label: String,
    pub runtime_label: String,
    pub compatible: bool,
    pub availability_detail: String,
    pub enabled: bool,
    pub removable: bool,
    pub install_path: String,
    pub models: Vec<PluginModelViewRow>,
    pub params: Vec<PluginParamViewRow>,
}

fn json_scalar_to_string(
    val: Option<&serde_json::Value>,
    kind: fw_protocol::plugin::PluginParamKind,
) -> String {
    let Some(v) = val else {
        return match kind {
            fw_protocol::plugin::PluginParamKind::Bool => "false".to_owned(),
            fw_protocol::plugin::PluginParamKind::Int => "0".to_owned(),
            fw_protocol::plugin::PluginParamKind::Float => "0".to_owned(),
            _ => String::new(),
        };
    };
    match v {
        serde_json::Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Declarative extension catalog projection (Viewer / Manager / Editor)
// ---------------------------------------------------------------------------

/// Build the globally unique contribution identifier `"plugin:<plugin_id>:<contrib_id>"`.
pub fn plugin_contrib_id(plugin_id: &str, contrib_id: &str) -> String {
    QuickSlotToken::format_id(plugin_id, contrib_id)
}

fn matches_target_app(
    manifest_apps: &[PluginTargetApp],
    item_apps: &[PluginTargetApp],
    target: PluginTargetApp,
) -> bool {
    if !item_apps.is_empty() {
        item_apps.contains(&target)
    } else if !manifest_apps.is_empty() {
        manifest_apps.contains(&target)
    } else {
        true
    }
}

fn is_valid_contrib_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.chars().any(char::is_whitespace)
}

fn target_panel_unique_id_from_trigger(
    plugin_id: &str,
    trigger: &PluginActionTrigger,
) -> Option<String> {
    match trigger {
        PluginActionTrigger::TogglePanel { panel_id } if !panel_id.trim().is_empty() => {
            Some(plugin_contrib_id(plugin_id, panel_id))
        }
        _ => None,
    }
}

/// Projected sidebar panel contributed by an enabled, compatible plugin for a target app.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPluginPanel {
    pub unique_id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_description: String,
    pub spec: PluginSidebarPanelSpec,
    pub params: Vec<PluginParamSpec>,
    pub param_values: BTreeMap<String, serde_json::Value>,
    pub granted_capabilities: Vec<String>,
    pub default_hook: String,
}

/// Projected quick-action toolbar button contributed by an enabled, compatible plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedQuickAction {
    pub unique_id: String,
    pub slot_token: QuickSlotToken,
    pub plugin_id: String,
    pub plugin_name: String,
    pub spec: PluginQuickActionSpec,
    pub target_panel_unique_id: Option<String>,
}

/// Projected context menu item contributed by an enabled, compatible plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedContextMenuItem {
    pub unique_id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub spec: PluginContextMenuSpec,
    pub target_panel_unique_id: Option<String>,
}

/// Projected options/workspace menu item contributed by an enabled, compatible plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedOptionsMenuItem {
    pub unique_id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub spec: PluginOptionsMenuSpec,
    pub target_panel_unique_id: Option<String>,
}

/// Enabled, capability-filtered UI extensions projected for a specific [`PluginTargetApp`].
#[derive(Debug, Clone, PartialEq)]
pub struct PluginExtensionCatalog {
    pub app: PluginTargetApp,
    pub panels: Vec<ProjectedPluginPanel>,
    pub quick_actions: Vec<ProjectedQuickAction>,
    pub context_menus: Vec<ProjectedContextMenuItem>,
    pub options_menus: Vec<ProjectedOptionsMenuItem>,
}

impl Default for PluginExtensionCatalog {
    fn default() -> Self {
        Self::empty(PluginTargetApp::Viewer)
    }
}

impl PluginExtensionCatalog {
    pub fn empty(app: PluginTargetApp) -> Self {
        Self {
            app,
            panels: Vec::new(),
            quick_actions: Vec::new(),
            context_menus: Vec::new(),
            options_menus: Vec::new(),
        }
    }

    /// Project all enabled and compatible plugins in `registry` for `app`, filtering every
    /// contribution surface by the plugin's negotiated capabilities.
    pub fn project(
        registry: &PluginRegistry,
        user_config: &PluginsUserConfig,
        app: PluginTargetApp,
    ) -> Self {
        let mut catalog = Self::empty(app);
        let mut seen_panels = BTreeSet::new();
        let mut seen_quick_actions = BTreeSet::new();
        let mut seen_context_menus = BTreeSet::new();
        let mut seen_options_menus = BTreeSet::new();

        for plugin in registry.plugins() {
            if !plugin.availability.is_available() || !user_config.is_enabled(&plugin.manifest.id) {
                continue;
            }

            let plugin_id = &plugin.manifest.id;
            let plugin_name = &plugin.manifest.name;
            let manifest_apps = &plugin.manifest.apps;
            let has_cap = |cap: &str| {
                plugin
                    .granted_capabilities
                    .iter()
                    .any(|granted| granted == cap)
            };

            let saved_params = user_config.params_for(plugin_id);
            let mut merged_param_values = BTreeMap::new();
            for param in &plugin.manifest.params {
                if let Some(default_val) = &param.default {
                    merged_param_values.insert(param.key.clone(), default_val.clone());
                }
            }
            for (k, v) in saved_params {
                merged_param_values.insert(k, v);
            }

            if has_cap(CAP_UI_SIDEBAR_PANEL) {
                for spec in &plugin.manifest.contributions.sidebar_panels {
                    if !is_valid_contrib_id(&spec.id)
                        || !matches_target_app(manifest_apps, &spec.apps, app)
                    {
                        continue;
                    }
                    let unique_id = plugin_contrib_id(plugin_id, &spec.id);
                    if !seen_panels.insert(unique_id.clone()) {
                        continue;
                    }
                    let params = if spec.param_keys.is_empty() {
                        plugin.manifest.params.clone()
                    } else {
                        plugin
                            .manifest
                            .params
                            .iter()
                            .filter(|p| spec.param_keys.iter().any(|k| k == &p.key))
                            .cloned()
                            .collect()
                    };
                    let default_hook = spec
                        .actions
                        .iter()
                        .find_map(|a| a.hook.as_deref())
                        .or_else(|| plugin.manifest.hooks.first().map(String::as_str))
                        .unwrap_or(HOOK_PHOTON_ACTION)
                        .to_owned();
                    catalog.panels.push(ProjectedPluginPanel {
                        unique_id,
                        plugin_id: plugin_id.clone(),
                        plugin_name: plugin_name.clone(),
                        plugin_description: plugin.manifest.description.clone(),
                        spec: spec.clone(),
                        params,
                        param_values: merged_param_values.clone(),
                        granted_capabilities: plugin.granted_capabilities.clone(),
                        default_hook,
                    });
                }
            }

            if has_cap(CAP_UI_QUICK_ACTION) {
                for spec in &plugin.manifest.contributions.quick_actions {
                    if !is_valid_contrib_id(&spec.id)
                        || !matches_target_app(manifest_apps, &spec.apps, app)
                    {
                        continue;
                    }
                    let unique_id = plugin_contrib_id(plugin_id, &spec.id);
                    if !seen_quick_actions.insert(unique_id.clone()) {
                        continue;
                    }
                    let target_panel_unique_id =
                        target_panel_unique_id_from_trigger(plugin_id, &spec.trigger);
                    catalog.quick_actions.push(ProjectedQuickAction {
                        unique_id,
                        slot_token: QuickSlotToken::new(plugin_id.clone(), spec.id.clone()),
                        plugin_id: plugin_id.clone(),
                        plugin_name: plugin_name.clone(),
                        spec: spec.clone(),
                        target_panel_unique_id,
                    });
                }
            }

            if has_cap(CAP_UI_CONTEXT_MENU) {
                for spec in &plugin.manifest.contributions.context_menus {
                    if !is_valid_contrib_id(&spec.id)
                        || !matches_target_app(manifest_apps, &spec.apps, app)
                    {
                        continue;
                    }
                    let unique_id = plugin_contrib_id(plugin_id, &spec.id);
                    if !seen_context_menus.insert(unique_id.clone()) {
                        continue;
                    }
                    let target_panel_unique_id =
                        target_panel_unique_id_from_trigger(plugin_id, &spec.trigger);
                    catalog.context_menus.push(ProjectedContextMenuItem {
                        unique_id,
                        plugin_id: plugin_id.clone(),
                        plugin_name: plugin_name.clone(),
                        spec: spec.clone(),
                        target_panel_unique_id,
                    });
                }
            }

            if has_cap(CAP_UI_OPTIONS_MENU) {
                for spec in &plugin.manifest.contributions.options_menus {
                    if !is_valid_contrib_id(&spec.id)
                        || !matches_target_app(manifest_apps, &spec.apps, app)
                    {
                        continue;
                    }
                    let unique_id = plugin_contrib_id(plugin_id, &spec.id);
                    if !seen_options_menus.insert(unique_id.clone()) {
                        continue;
                    }
                    let target_panel_unique_id = match &spec.kind {
                        PluginOptionsMenuKind::TogglePanel { panel_id }
                            if !panel_id.trim().is_empty() =>
                        {
                            Some(plugin_contrib_id(plugin_id, panel_id))
                        }
                        _ => None,
                    };
                    catalog.options_menus.push(ProjectedOptionsMenuItem {
                        unique_id,
                        plugin_id: plugin_id.clone(),
                        plugin_name: plugin_name.clone(),
                        spec: spec.clone(),
                        target_panel_unique_id,
                    });
                }
            }
        }

        catalog
    }

    pub fn find_panel(&self, unique_id: &str) -> Option<&ProjectedPluginPanel> {
        self.panels.iter().find(|p| p.unique_id == unique_id)
    }

    pub fn find_quick_action(&self, unique_id: &str) -> Option<&ProjectedQuickAction> {
        self.quick_actions.iter().find(|q| q.unique_id == unique_id)
    }

    pub fn find_context_menu(&self, unique_id: &str) -> Option<&ProjectedContextMenuItem> {
        self.context_menus.iter().find(|c| c.unique_id == unique_id)
    }

    pub fn find_options_menu(&self, unique_id: &str) -> Option<&ProjectedOptionsMenuItem> {
        self.options_menus.iter().find(|o| o.unique_id == unique_id)
    }

    pub fn context_menus_for_target(
        &self,
        target: PluginContextTarget,
    ) -> Vec<&ProjectedContextMenuItem> {
        self.context_menus
            .iter()
            .filter(|item| item.spec.targets.is_empty() || item.spec.targets.contains(&target))
            .collect()
    }

    pub fn options_menus_for_surface(
        &self,
        surface: &PluginOptionsSurface,
    ) -> Vec<&ProjectedOptionsMenuItem> {
        self.options_menus
            .iter()
            .filter(|item| item.spec.surfaces.contains(surface))
            .collect()
    }

    pub fn default_visible_quick_action_tokens(&self) -> Vec<QuickSlotToken> {
        self.quick_actions
            .iter()
            .filter(|q| q.spec.default_visible)
            .map(|q| q.slot_token.clone())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Generic background plugin action runner
// ---------------------------------------------------------------------------

/// Default worker threads spawned lazily by [`PluginActionRunner`].
pub const DEFAULT_ACTION_WORKERS: usize = 2;
/// Default bounded job queue depth for [`PluginActionRunner`].
pub const DEFAULT_ACTION_QUEUE_CAPACITY: usize = 32;
/// Default bounded event queue depth for [`PluginActionRunner`].
pub const DEFAULT_ACTION_EVENT_CAPACITY: usize = 128;

/// Submission descriptor for [`PluginActionRunner::submit`].
#[derive(Debug, Clone)]
pub struct PluginActionJobRequest {
    pub job_id: String,
    pub plugin_id: String,
    pub process_spec: PluginProcessSpec,
    pub request: PluginRequest,
    pub timeout: Option<Duration>,
}

impl PluginActionJobRequest {
    #[allow(clippy::too_many_arguments)]
    pub fn invoke_action(
        job_id: impl Into<String>,
        plugin: &DiscoveredPlugin,
        hook: impl Into<String>,
        app: PluginTargetApp,
        action_id: impl Into<String>,
        panel_id: Option<String>,
        params: serde_json::Value,
        context: PluginActionContext,
    ) -> Self {
        let job_id = job_id.into();
        Self {
            plugin_id: plugin.manifest.id.clone(),
            process_spec: plugin.process_spec(),
            request: PluginRequest::InvokeAction {
                schema_version: PLUGIN_SCHEMA_VERSION,
                job_id: job_id.clone(),
                hook: hook.into(),
                app,
                action_id: action_id.into(),
                panel_id,
                granted_capabilities: plugin.granted_capabilities.clone(),
                params,
                context: Box::new(context),
            },
            timeout: None,
            job_id,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// Progress or completion event emitted asynchronously by [`PluginActionRunner`].
#[derive(Debug, Clone, PartialEq)]
pub enum PluginActionEvent {
    Progress {
        job_id: String,
        plugin_id: String,
        progress: JobProgress,
    },
    Finished {
        job_id: String,
        plugin_id: String,
        outcome: PluginActionOutcome,
    },
}

struct QueuedActionJob {
    job: PluginActionJobRequest,
    cancel: Arc<AtomicBool>,
}

/// Non-blocking, lazily spawned worker pool for running plugin actions out-of-process with
/// bounded `mpsc` channels, cooperative [`AtomicBool`] cancellation, timeouts, crash isolation,
/// and repaint notifications.
pub struct PluginActionRunner {
    job_tx: Mutex<Option<SyncSender<QueuedActionJob>>>,
    job_rx: Arc<Mutex<Receiver<QueuedActionJob>>>,
    event_tx: SyncSender<PluginActionEvent>,
    event_rx: Mutex<Receiver<PluginActionEvent>>,
    active_cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    max_workers: usize,
    shutting_down: Arc<AtomicBool>,
    repaint_hook: Arc<dyn Fn() + Send + Sync>,
}

impl Default for PluginActionRunner {
    fn default() -> Self {
        Self::new(Arc::new(|| {}))
    }
}

impl PluginActionRunner {
    /// Construct a runner with zero background threads until the first job is submitted.
    pub fn new(repaint_hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::with_limits(
            repaint_hook,
            DEFAULT_ACTION_WORKERS,
            DEFAULT_ACTION_QUEUE_CAPACITY,
            DEFAULT_ACTION_EVENT_CAPACITY,
        )
    }

    pub fn with_limits(
        repaint_hook: Arc<dyn Fn() + Send + Sync>,
        max_workers: usize,
        queue_capacity: usize,
        event_capacity: usize,
    ) -> Self {
        let (job_tx, job_rx) = mpsc::sync_channel(queue_capacity.max(1));
        let (event_tx, event_rx) = mpsc::sync_channel(event_capacity.max(2));
        Self {
            job_tx: Mutex::new(Some(job_tx)),
            job_rx: Arc::new(Mutex::new(job_rx)),
            event_tx,
            event_rx: Mutex::new(event_rx),
            active_cancels: Arc::new(Mutex::new(BTreeMap::new())),
            workers: Mutex::new(Vec::new()),
            max_workers: max_workers.max(1),
            shutting_down: Arc::new(AtomicBool::new(false)),
            repaint_hook,
        }
    }

    pub fn repaint_hook(&self) -> &Arc<dyn Fn() + Send + Sync> {
        &self.repaint_hook
    }

    /// Enqueue a plugin action job without blocking the caller.
    pub fn submit(&self, job: PluginActionJobRequest) -> Result<CancelFlag, PluginRuntimeError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PluginRuntimeError::new(
                "shutting_down",
                "plugin action runner is shutting down",
            ));
        }
        let cancel = CancelFlag::new();
        {
            let mut active = lock_unpoisoned(&self.active_cancels);
            if active.contains_key(&job.job_id) {
                return Err(PluginRuntimeError::new(
                    "duplicate_job_id",
                    format!("job '{}' is already active", job.job_id),
                ));
            }
            active.insert(job.job_id.clone(), cancel.handle());
        }

        if let Err(err) = self.ensure_worker_started() {
            lock_unpoisoned(&self.active_cancels).remove(&job.job_id);
            return Err(err);
        }

        let tx_guard = lock_unpoisoned(&self.job_tx);
        let Some(tx) = tx_guard.as_ref() else {
            lock_unpoisoned(&self.active_cancels).remove(&job.job_id);
            return Err(PluginRuntimeError::new(
                "shutting_down",
                "plugin action runner is shutting down",
            ));
        };
        let job_id = job.job_id.clone();
        match tx.try_send(QueuedActionJob {
            job,
            cancel: cancel.handle(),
        }) {
            Ok(()) => Ok(cancel),
            Err(TrySendError::Full(_)) => {
                lock_unpoisoned(&self.active_cancels).remove(&job_id);
                Err(PluginRuntimeError::new(
                    "queue_full",
                    "plugin action queue is full",
                ))
            }
            Err(TrySendError::Disconnected(_)) => {
                lock_unpoisoned(&self.active_cancels).remove(&job_id);
                Err(PluginRuntimeError::new(
                    "shutting_down",
                    "plugin action queue disconnected",
                ))
            }
        }
    }

    fn ensure_worker_started(&self) -> Result<(), PluginRuntimeError> {
        let mut workers = lock_unpoisoned(&self.workers);
        let active_count = lock_unpoisoned(&self.active_cancels).len();
        if workers.len() >= self.max_workers
            || (workers.len() >= active_count && !workers.is_empty())
        {
            return Ok(());
        }
        let worker_idx = workers.len();
        let job_rx = Arc::clone(&self.job_rx);
        let event_tx = self.event_tx.clone();
        let active_cancels = Arc::clone(&self.active_cancels);
        let shutting_down = Arc::clone(&self.shutting_down);
        let repaint_hook = Arc::clone(&self.repaint_hook);
        let handle = thread::Builder::new()
            .name(format!("photon-plugin-worker-{worker_idx}"))
            .spawn(move || {
                action_worker_loop(
                    job_rx,
                    event_tx,
                    active_cancels,
                    shutting_down,
                    repaint_hook,
                );
            })
            .map_err(|err| {
                PluginRuntimeError::new(
                    "spawn_failed",
                    format!("failed to spawn plugin worker: {err}"),
                )
            })?;
        workers.push(handle);
        Ok(())
    }

    /// Signal cooperative cancellation for a specific active or queued `job_id`.
    pub fn cancel(&self, job_id: &str) -> bool {
        let active = lock_unpoisoned(&self.active_cancels);
        if let Some(flag) = active.get(job_id) {
            flag.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Signal cooperative cancellation for all active and queued jobs.
    pub fn cancel_all(&self) {
        let active = lock_unpoisoned(&self.active_cancels);
        for flag in active.values() {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn active_job_ids(&self) -> Vec<String> {
        lock_unpoisoned(&self.active_cancels)
            .keys()
            .cloned()
            .collect()
    }

    pub fn is_busy(&self) -> bool {
        !lock_unpoisoned(&self.active_cancels).is_empty()
    }

    /// Non-blocking receive of the next queued event.
    pub fn try_recv(&self) -> Option<PluginActionEvent> {
        lock_unpoisoned(&self.event_rx).try_recv().ok()
    }

    /// Drain all currently buffered events without blocking.
    pub fn drain_events(&self) -> Vec<PluginActionEvent> {
        let rx = lock_unpoisoned(&self.event_rx);
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    }

    /// Wait up to `timeout` for the next event (handy for headless/CLI/tests).
    pub fn recv_timeout(&self, timeout: Duration) -> Option<PluginActionEvent> {
        lock_unpoisoned(&self.event_rx).recv_timeout(timeout).ok()
    }

    /// Cancel active jobs, close the submission queue, and join worker threads.
    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.cancel_all();
        lock_unpoisoned(&self.job_tx).take();
        let handles: Vec<JoinHandle<()>> = lock_unpoisoned(&self.workers).drain(..).collect();
        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl Drop for PluginActionRunner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn action_worker_loop(
    job_rx: Arc<Mutex<Receiver<QueuedActionJob>>>,
    event_tx: SyncSender<PluginActionEvent>,
    active_cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    shutting_down: Arc<AtomicBool>,
    repaint_hook: Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        if shutting_down.load(Ordering::Acquire) {
            break;
        }
        let next = {
            let rx = lock_unpoisoned(&job_rx);
            rx.recv()
        };
        let Ok(queued) = next else {
            break;
        };
        let job_id = queued.job.job_id.clone();
        let plugin_id = queued.job.plugin_id.clone();
        let res = catch_unwind(AssertUnwindSafe(|| {
            execute_queued_action(queued, &event_tx, &active_cancels, &repaint_hook);
        }));
        if let Err(payload) = res {
            lock_unpoisoned(&active_cancels).remove(&job_id);
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "plugin worker panicked".to_owned());
            let _ = event_tx.send(PluginActionEvent::Finished {
                job_id,
                plugin_id,
                outcome: PluginActionOutcome::Failed {
                    code: "worker_panic".to_owned(),
                    message: msg,
                },
            });
            repaint_hook();
        }
    }
}

fn execute_queued_action(
    queued: QueuedActionJob,
    event_tx: &SyncSender<PluginActionEvent>,
    active_cancels: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    repaint_hook: &Arc<dyn Fn() + Send + Sync>,
) {
    let QueuedActionJob { job, cancel } = queued;
    let job_id = job.job_id.clone();
    let plugin_id = job.plugin_id.clone();

    let mut spawned_process: Option<PluginProcess> = None;
    let outcome = if cancel.load(Ordering::Acquire) {
        PluginActionOutcome::Cancelled
    } else {
        let mut spec = job.process_spec;
        if let Some(timeout) = job.timeout {
            spec.timeout = timeout;
        }
        match PluginProcess::spawn(&spec) {
            Ok(mut process) => {
                let outcome = process.run_action_job(&job.request, Some(&cancel), |progress| {
                    let _ = event_tx.try_send(PluginActionEvent::Progress {
                        job_id: job_id.clone(),
                        plugin_id: plugin_id.clone(),
                        progress,
                    });
                    repaint_hook();
                });
                spawned_process = Some(process);
                outcome
            }
            Err(err) => PluginActionOutcome::Failed {
                code: err.code.to_owned(),
                message: err.message,
            },
        }
    };

    lock_unpoisoned(active_cancels).remove(&job_id);
    let _ = event_tx.send(PluginActionEvent::Finished {
        job_id,
        plugin_id,
        outcome,
    });
    repaint_hook();

    if let Some(mut process) = spawned_process {
        process.terminate(DEFAULT_CANCEL_GRACE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fw_protocol::plugin::{
        CAP_PROGRESS_CANCEL, CAP_REGION_GEOMETRY, CAP_REGION_SNAPSHOT, CanvasRect,
        HOOK_IMAGE_REGION_ACTION, RegionGeometry, RegionSnapshotDescriptor, SourceRect,
    };
    use std::sync::atomic::AtomicBool;

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "fw-plugin-{tag}-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_plugin(root: &Path, id: &str, manifest: &str, script: &str) -> PathBuf {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(PLUGIN_MANIFEST_FILE), manifest).unwrap();
        let entry = dir.join("run-plugin");
        std::fs::write(&entry, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    fn manifest_json(id: &str, requires: &[&str], optional: &[&str]) -> String {
        serde_json::json!({
            "id": id,
            "name": "Fixture",
            "version": "0.1.0",
            "entrypoint": "./run-plugin",
            "hooks": [HOOK_IMAGE_REGION_ACTION],
            "operations": ["ocr", "ocr_translate"],
            "requires": requires,
            "optional": optional
        })
        .to_string()
    }

    fn host_caps() -> Vec<String> {
        vec![
            CAP_REGION_SNAPSHOT.to_owned(),
            CAP_REGION_GEOMETRY.to_owned(),
            CAP_PROGRESS_CANCEL.to_owned(),
        ]
    }

    fn sample_request(job_id: &str) -> PluginRequest {
        PluginRequest::Run {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: job_id.to_owned(),
            hook: HOOK_IMAGE_REGION_ACTION.to_owned(),
            operation: fw_protocol::plugin::RegionOperation::Ocr,
            granted_capabilities: host_caps(),
            params: serde_json::json!({}),
            snapshot: Box::new(RegionSnapshotDescriptor {
                path: PathBuf::from("/tmp/region.png"),
                format: "png".to_owned(),
                width: 16,
                height: 16,
                checksum: None,
                source: None,
            }),
            geometry: Box::new(RegionGeometry {
                source: SourceRect {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                display: CanvasRect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                layout: "single".to_owned(),
                page_rects: Vec::new(),
            }),
        }
    }

    #[test]
    fn plugin_ids_and_entrypoints_are_contained() {
        assert!(is_valid_plugin_id("org.photon.ocr-translate"));
        assert!(!is_valid_plugin_id(""));
        assert!(!is_valid_plugin_id("../escape"));
        assert!(!is_valid_plugin_id("a/b"));
        assert!(is_contained_relative_path("./run-plugin"));
        assert!(is_contained_relative_path("bin/run.sh"));
        assert!(!is_contained_relative_path("../run"));
        assert!(!is_contained_relative_path("/usr/bin/env"));
        assert!(!is_contained_relative_path("./"));
    }

    #[test]
    fn negotiation_splits_requires_and_optional() {
        let manifest = PluginManifest {
            id: "org.test.neg".to_owned(),
            name: "Neg".to_owned(),
            version: "0.1.0".to_owned(),
            api_version: PLUGIN_API_VERSION.to_owned(),
            entrypoint: "./run-plugin".to_owned(),
            hooks: vec![HOOK_IMAGE_REGION_ACTION.to_owned()],
            operations: Vec::new(),
            requires: vec![
                CAP_REGION_SNAPSHOT.to_owned(),
                "photon.cap.nope.v1".to_owned(),
            ],
            optional: vec![CAP_PROGRESS_CANCEL.to_owned()],
            params: Vec::new(),
            models: Vec::new(),
            description: String::new(),
            runtime: Default::default(),
            model_runtime: Default::default(),
            apps: Vec::new(),
            contributions: Default::default(),
            network_required: false,
            memory_hint_mib: 0,
        };
        let (availability, granted) = negotiate(&manifest, &host_caps());
        assert_eq!(
            availability,
            PluginAvailability::Incompatible {
                missing: vec!["photon.cap.nope.v1".to_owned()]
            }
        );
        assert_eq!(
            granted,
            vec![
                CAP_REGION_SNAPSHOT.to_owned(),
                CAP_PROGRESS_CANCEL.to_owned()
            ]
        );
    }

    #[test]
    fn discovery_prefers_first_dir_and_rejects_bad_manifests() {
        let root = temp_root("discover");
        let first = root.join("a");
        let second = root.join("b");
        write_plugin(
            &first,
            "org.test.good",
            &manifest_json("org.test.good", &[CAP_REGION_SNAPSHOT], &[]),
            "#!/bin/sh\nexit 0\n",
        );
        write_plugin(
            &second,
            "org.test.good",
            &manifest_json("org.test.good", &[CAP_REGION_SNAPSHOT], &[]),
            "#!/bin/sh\nexit 0\n",
        );
        write_plugin(
            &second,
            "org.test.escape",
            &manifest_json("org.test.escape", &[], &[]).replace("./run-plugin", "../run-plugin"),
            "#!/bin/sh\nexit 0\n",
        );
        write_plugin(
            &second,
            "org.test.badjson",
            "{ not json",
            "#!/bin/sh\nexit 0\n",
        );
        let registry = PluginRegistry::discover(vec![first.clone(), second], &host_caps());
        assert_eq!(registry.plugins().len(), 1);
        assert_eq!(registry.plugins()[0].dir, first.join("org.test.good"));
        let codes: Vec<_> = registry
            .rejected()
            .iter()
            .map(|r| r.code.as_str())
            .collect();
        assert!(codes.contains(&"duplicate_id"));
        assert!(codes.contains(&"entrypoint_escape"));
        assert!(codes.contains(&"invalid_json"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_is_lazy_about_missing_dirs() {
        let root = temp_root("lazy");
        let registry = PluginRegistry::discover(vec![root.join("missing")], &host_caps());
        assert!(registry.plugins().is_empty());
        assert!(registry.rejected().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn process_runs_job_with_progress_and_result() {
        let root = temp_root("run");
        let script = r#"#!/bin/sh
IFS= read -r req
job=$(printf '%s\n' "$req" | sed -n 's/.*"job_id":"\([^"]*\)".*/\1/p' | head -n1)
printf '{"type":"progress","schema_version":1,"job_id":"%s","progress":{"percent":40.0,"stage":"ocr","message":"half"}}\n' "$job"
printf '{"type":"result","schema_version":1,"job_id":"%s","result":{"operation":"ocr","ocr_blocks":[{"rect":{"x":0.1,"y":0.2,"width":0.3,"height":0.4},"text":"hello","confidence":0.9}],"translations":[]}}\n' "$job"
"#;
        write_plugin(
            &root,
            "org.test.run",
            &manifest_json("org.test.run", &[CAP_REGION_SNAPSHOT], &[]),
            script,
        );
        let registry = PluginRegistry::discover(vec![root.clone()], &host_caps());
        let plugin = registry.find("org.test.run").expect("discovered");
        let mut process = PluginProcess::spawn(&PluginProcessSpec::for_plugin(plugin)).unwrap();
        let mut seen = Vec::new();
        let outcome = process.run_job(&sample_request("job-1"), None, |progress| {
            seen.push(progress.percent)
        });
        match outcome {
            PluginJobOutcome::Result(result) => {
                assert_eq!(result.ocr_blocks.len(), 1);
                assert_eq!(result.ocr_blocks[0].text, "hello");
            }
            other => panic!("expected result, got {other:?}"),
        }
        assert_eq!(seen, vec![40.0]);
        process.terminate(DEFAULT_CANCEL_GRACE);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn cancel_flag_short_circuits_a_silent_plugin() {
        let root = temp_root("cancel");
        let script = "#!/bin/sh\nIFS= read -r req\nsleep 5\n";
        write_plugin(
            &root,
            "org.test.cancel",
            &manifest_json("org.test.cancel", &[], &[]),
            script,
        );
        let registry = PluginRegistry::discover(vec![root.clone()], &host_caps());
        let plugin = registry.find("org.test.cancel").unwrap();
        let mut process = PluginProcess::spawn(&PluginProcessSpec::for_plugin(plugin)).unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&flag);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            setter.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let outcome = process.run_job(&sample_request("job-c"), Some(&flag), |_| {});
        handle.join().unwrap();
        assert_eq!(outcome, PluginJobOutcome::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(3));
        process.terminate(DEFAULT_CANCEL_GRACE);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn crash_and_garbage_output_are_clean_failures() {
        let root = temp_root("crash");
        write_plugin(
            &root,
            "org.test.crash",
            &manifest_json("org.test.crash", &[], &[]),
            "#!/bin/sh\nIFS= read -r req\nexit 3\n",
        );
        write_plugin(
            &root,
            "org.test.garbage",
            &manifest_json("org.test.garbage", &[], &[]),
            "#!/bin/sh\nIFS= read -r req\nprintf 'not json\\n'\n",
        );
        let registry = PluginRegistry::discover(vec![root.clone()], &host_caps());

        let crash = registry.find("org.test.crash").unwrap();
        let mut process = PluginProcess::spawn(&PluginProcessSpec::for_plugin(crash)).unwrap();
        match process.run_job(&sample_request("job-x"), None, |_| {}) {
            PluginJobOutcome::Failed { code, .. } => {
                assert!(code.starts_with("child_exited"), "unexpected code {code}");
            }
            other => panic!("expected clean failure, got {other:?}"),
        }

        let garbage = registry.find("org.test.garbage").unwrap();
        let mut process = PluginProcess::spawn(&PluginProcessSpec::for_plugin(garbage)).unwrap();
        match process.run_job(&sample_request("job-g"), None, |_| {}) {
            PluginJobOutcome::Failed { code, message } => {
                assert_eq!(code, "protocol_violation");
                assert!(message.contains("invalid NDJSON"));
            }
            other => panic!("expected protocol violation, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn job_timeout_returns_structured_failure() {
        let root = temp_root("timeout");
        write_plugin(
            &root,
            "org.test.hang",
            &manifest_json("org.test.hang", &[], &[]),
            "#!/bin/sh\nIFS= read -r req\nsleep 5\n",
        );
        let registry = PluginRegistry::discover(vec![root.clone()], &host_caps());
        let plugin = registry.find("org.test.hang").unwrap();
        let spec = PluginProcessSpec::for_plugin(plugin).timeout(Duration::from_millis(250));
        let mut process = PluginProcess::spawn(&spec).unwrap();
        match process.run_job(&sample_request("job-t"), None, |_| {}) {
            PluginJobOutcome::Failed { code, .. } => assert_eq!(code, "job_timeout"),
            other => panic!("expected timeout, got {other:?}"),
        }
        process.terminate(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_uninstall_user_state_and_model_download_work() {
        let root = temp_root("manage");
        let src_dir = root.join("src_plugin");
        let dest_plugins = root.join("installed_plugins");
        let state_file = root.join("plugins_state.json");
        let model_src = root.join("fixture_model.bin");
        let model_bytes = b"photon-ai-model-payload-123456";
        std::fs::write(&model_src, model_bytes).unwrap();

        let manifest = serde_json::json!({
            "id": "org.photon.test.installer",
            "name": "Installer Test Plugin",
            "version": "1.2.3",
            "description": "Test OCR model downloader plugin",
            "entrypoint": "./run-plugin",
            "hooks": [HOOK_IMAGE_REGION_ACTION],
            "operations": ["ocr"],
            "models": [{
                "id": "ocr-small",
                "name": "OCR Small v1",
                "description": "Lightweight test weights",
                "size_bytes": model_bytes.len(),
                "url": format!("file://{}", model_src.display()),
                "filename": "ocr_small.bin"
            }]
        })
        .to_string();
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join(PLUGIN_MANIFEST_FILE), manifest).unwrap();
        std::fs::write(src_dir.join("run-plugin"), "#!/bin/sh\n").unwrap();

        let installed = install_plugin_from_path_into(&src_dir, &dest_plugins, &host_caps())
            .expect("install plugin");
        assert_eq!(installed.manifest.id, "org.photon.test.installer");
        assert!(
            dest_plugins
                .join("org.photon.test.installer/plugin.json")
                .is_file()
        );

        let models = list_plugin_model_statuses(&installed);
        assert_eq!(models.len(), 1);
        assert!(!models[0].installed);

        let cancel = AtomicBool::new(false);
        let downloaded = download_plugin_model_blocking(
            &installed.dir,
            &installed.manifest.models[0],
            &cancel,
            |_, _| {},
        )
        .expect("model download");
        assert!(downloaded.is_file());
        assert_eq!(std::fs::read(&downloaded).unwrap(), model_bytes);
        assert!(list_plugin_model_statuses(&installed)[0].installed);

        remove_plugin_model(&installed, "ocr-small").expect("remove model");
        assert!(!list_plugin_model_statuses(&installed)[0].installed);

        let mut cfg = load_plugins_user_config(Some(&state_file));
        assert!(cfg.is_enabled("org.photon.test.installer"));
        cfg.set_enabled("org.photon.test.installer", false);
        cfg.set_params(
            "org.photon.test.installer",
            BTreeMap::from([("threads".to_owned(), serde_json::json!(4))]),
        );
        save_plugins_user_config(&cfg, Some(&state_file)).expect("save state");
        let reloaded = load_plugins_user_config(Some(&state_file));
        assert!(!reloaded.is_enabled("org.photon.test.installer"));
        assert_eq!(
            reloaded
                .params_for("org.photon.test.installer")
                .get("threads"),
            Some(&serde_json::json!(4))
        );

        uninstall_plugin_from_root("org.photon.test.installer", &dest_plugins).expect("uninstall");
        assert!(!dest_plugins.join("org.photon.test.installer").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extension_catalog_projects_enabled_compatible_app_and_capability_filtered_items() {
        let root = temp_root("ext-catalog");
        let ocr_manifest = serde_json::json!({
            "id": "org.photon.ocr-translate",
            "name": "OCR & Translate",
            "version": "1.0.0",
            "entrypoint": "./run-plugin",
            "apps": ["viewer", "editor"],
            "hooks": [HOOK_IMAGE_REGION_ACTION, HOOK_PHOTON_ACTION],
            "requires": [CAP_UI_SIDEBAR_PANEL, CAP_REGION_SNAPSHOT],
            "optional": [CAP_UI_QUICK_ACTION, CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU],
            "params": [
                {"key": "target_language", "label": "Target Language", "type": "language", "default": "vi"},
                {"key": "auto_translate", "label": "Auto Translate", "type": "bool", "default": true}
            ],
            "contributions": {
                "sidebar_panels": [{
                    "id": "ocr_panel",
                    "title": "OCR & Translate",
                    "apps": ["viewer"],
                    "tool_mode": "region_select",
                    "result_layout": "region_overlays",
                    "param_keys": ["target_language"],
                    "actions": [{"id": "run_ocr", "label": "Run", "primary": true}]
                }],
                "quick_actions": [{
                    "id": "toggle_ocr",
                    "label": "OCR",
                    "default_visible": true,
                    "trigger": {"type": "toggle_panel", "panel_id": "ocr_panel"}
                }],
                "context_menus": [{
                    "id": "ctx_ocr",
                    "label": "Recognize Region",
                    "targets": ["viewer_canvas"],
                    "trigger": {"type": "run_action", "action_id": "run_ocr"}
                }],
                "options_menus": [{
                    "id": "opt_auto",
                    "label": "Auto Translate",
                    "surfaces": [{"type": "panel_options", "panel_id": "ocr_panel"}],
                    "kind": {"type": "toggle_param", "param_key": "auto_translate"}
                }]
            }
        })
        .to_string();
        write_plugin(
            &root,
            "org.photon.ocr-translate",
            &ocr_manifest,
            "#!/bin/sh\n",
        );

        // Plugin missing CAP_UI_QUICK_ACTION in requires/optional should NOT emit quick actions.
        let no_qa_manifest = serde_json::json!({
            "id": "org.photon.panel-only",
            "name": "Panel Only",
            "version": "1.0.0",
            "entrypoint": "./run-plugin",
            "apps": ["viewer"],
            "requires": [CAP_UI_SIDEBAR_PANEL],
            "contributions": {
                "sidebar_panels": [{"id": "info", "title": "Extra Info"}],
                "quick_actions": [{
                    "id": "should_hide",
                    "label": "Hidden",
                    "default_visible": true,
                    "trigger": {"type": "open_settings"}
                }]
            }
        })
        .to_string();
        write_plugin(
            &root,
            "org.photon.panel-only",
            &no_qa_manifest,
            "#!/bin/sh\n",
        );

        let host_caps = vec![
            CAP_UI_SIDEBAR_PANEL.to_owned(),
            CAP_UI_QUICK_ACTION.to_owned(),
            CAP_UI_CONTEXT_MENU.to_owned(),
            CAP_UI_OPTIONS_MENU.to_owned(),
            CAP_REGION_SNAPSHOT.to_owned(),
        ];
        let registry = PluginRegistry::discover(vec![root.clone()], &host_caps);
        let mut user_cfg = PluginsUserConfig::default();
        user_cfg.set_params(
            "org.photon.ocr-translate",
            BTreeMap::from([("target_language".to_owned(), serde_json::json!("en"))]),
        );

        let viewer_cat =
            PluginExtensionCatalog::project(&registry, &user_cfg, PluginTargetApp::Viewer);
        assert_eq!(viewer_cat.panels.len(), 2);
        let ocr_panel = viewer_cat
            .find_panel("plugin:org.photon.ocr-translate:ocr_panel")
            .expect("ocr panel projected");
        assert_eq!(ocr_panel.params.len(), 1);
        assert_eq!(ocr_panel.params[0].key, "target_language");
        assert_eq!(
            ocr_panel.param_values.get("target_language"),
            Some(&serde_json::json!("en"))
        );

        assert_eq!(viewer_cat.quick_actions.len(), 1);
        assert_eq!(
            viewer_cat.quick_actions[0].unique_id,
            "plugin:org.photon.ocr-translate:toggle_ocr"
        );
        assert_eq!(
            viewer_cat.quick_actions[0]
                .target_panel_unique_id
                .as_deref(),
            Some("plugin:org.photon.ocr-translate:ocr_panel")
        );
        assert_eq!(viewer_cat.default_visible_quick_action_tokens().len(), 1);
        assert_eq!(
            viewer_cat
                .context_menus_for_target(PluginContextTarget::ViewerCanvas)
                .len(),
            1
        );
        assert_eq!(
            viewer_cat
                .options_menus_for_surface(&PluginOptionsSurface::PanelOptions {
                    panel_id: "ocr_panel".to_owned()
                })
                .len(),
            1
        );

        // Manager is not in org.photon.ocr-translate.apps or org.photon.panel-only.apps
        let manager_cat =
            PluginExtensionCatalog::project(&registry, &user_cfg, PluginTargetApp::Manager);
        assert!(manager_cat.panels.is_empty());
        assert!(manager_cat.quick_actions.is_empty());

        // Editor is in org.photon.ocr-translate.apps (quick_action inherits manifest apps),
        // while sidebar_panels explicitly restricted apps to ["viewer"].
        let editor_cat =
            PluginExtensionCatalog::project(&registry, &user_cfg, PluginTargetApp::Editor);
        assert!(editor_cat.panels.is_empty());
        assert_eq!(editor_cat.quick_actions.len(), 1);

        // Disabling plugin removes all its projected contributions.
        user_cfg.set_enabled("org.photon.ocr-translate", false);
        let disabled_cat =
            PluginExtensionCatalog::project(&registry, &user_cfg, PluginTargetApp::Viewer);
        assert_eq!(disabled_cat.panels.len(), 1);
        assert_eq!(disabled_cat.panels[0].plugin_id, "org.photon.panel-only");
        assert!(disabled_cat.quick_actions.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn action_runner_runs_invoke_action_with_progress_cancel_and_timeout() {
        use std::sync::atomic::AtomicUsize;

        let root = temp_root("action-runner");
        let ok_script = r#"#!/bin/sh
IFS= read -r req
job=$(printf '%s\n' "$req" | sed -n 's/.*"job_id":"\([^"]*\)".*/\1/p' | head -n1)
printf '{"type":"progress","schema_version":1,"job_id":"%s","progress":{"percent":50.0,"stage":"tag","message":"working"}}\n' "$job"
printf '{"type":"action_result","schema_version":1,"job_id":"%s","result":{"notice":{"message":"Done","tone":"success"},"inspector_sections":[{"title":"Info","rows":[{"key":"Files","value":"1"}]}],"text_blocks":[{"title":"Output","text":"ok","copyable":true}]}}\n' "$job"
"#;
        let slow_script = "#!/bin/sh\nIFS= read -r req\nsleep 5\n";

        let manifest = serde_json::json!({
            "id": "org.photon.runner-ok",
            "name": "Runner OK",
            "version": "1.0.0",
            "entrypoint": "./run-plugin",
            "hooks": [HOOK_PHOTON_ACTION]
        })
        .to_string();
        write_plugin(&root, "org.photon.runner-ok", &manifest, ok_script);

        let slow_manifest = serde_json::json!({
            "id": "org.photon.runner-slow",
            "name": "Runner Slow",
            "version": "1.0.0",
            "entrypoint": "./run-plugin",
            "hooks": [HOOK_PHOTON_ACTION]
        })
        .to_string();
        write_plugin(&root, "org.photon.runner-slow", &slow_manifest, slow_script);

        let registry = PluginRegistry::discover(vec![root.clone()], &[]);
        let ok_plugin = registry.find("org.photon.runner-ok").unwrap();
        let slow_plugin = registry.find("org.photon.runner-slow").unwrap();

        let repaints = Arc::new(AtomicUsize::new(0));
        let repaints_hook = Arc::clone(&repaints);
        let runner = PluginActionRunner::new(Arc::new(move || {
            repaints_hook.fetch_add(1, Ordering::Relaxed);
        }));

        // 1. Happy path with progress + ActionResult + repaint notifications
        let job = PluginActionJobRequest::invoke_action(
            "job-ok",
            ok_plugin,
            HOOK_PHOTON_ACTION,
            PluginTargetApp::Manager,
            "inspect",
            None,
            serde_json::json!({}),
            PluginActionContext::default(),
        );
        runner.submit(job).unwrap();

        let mut saw_progress = false;
        let mut finished = None;
        for _ in 0..10 {
            let Some(ev) = runner.recv_timeout(Duration::from_secs(3)) else {
                break;
            };
            match ev {
                PluginActionEvent::Progress { progress, .. } => {
                    assert_eq!(progress.percent, 50.0);
                    saw_progress = true;
                }
                PluginActionEvent::Finished { outcome, .. } => {
                    finished = Some(outcome);
                    break;
                }
            }
        }
        assert!(saw_progress);
        match finished.expect("finished event") {
            PluginActionOutcome::ActionResult(res) => {
                assert_eq!(res.notice.as_ref().unwrap().message, "Done");
                assert_eq!(res.inspector_sections[0].rows[0].value, "1");
                assert_eq!(res.text_blocks[0].text, "ok");
            }
            other => panic!("expected ActionResult, got {other:?}"),
        }
        assert!(repaints.load(Ordering::Relaxed) >= 2);
        assert!(!runner.is_busy());

        // 2. Cooperative cancel
        let cancel_job = PluginActionJobRequest::invoke_action(
            "job-cancel",
            slow_plugin,
            HOOK_PHOTON_ACTION,
            PluginTargetApp::Editor,
            "slow",
            None,
            serde_json::json!({}),
            PluginActionContext::default(),
        );
        runner.submit(cancel_job).unwrap();
        assert!(runner.cancel("job-cancel"));
        let ev = runner
            .recv_timeout(Duration::from_secs(3))
            .expect("cancel finished");
        assert_eq!(
            ev,
            PluginActionEvent::Finished {
                job_id: "job-cancel".to_owned(),
                plugin_id: "org.photon.runner-slow".to_owned(),
                outcome: PluginActionOutcome::Cancelled,
            }
        );

        // 3. Timeout
        let timeout_job = PluginActionJobRequest::invoke_action(
            "job-timeout",
            slow_plugin,
            HOOK_PHOTON_ACTION,
            PluginTargetApp::Viewer,
            "hang",
            None,
            serde_json::json!({}),
            PluginActionContext::default(),
        )
        .with_timeout(Duration::from_millis(200));
        runner.submit(timeout_job).unwrap();
        let ev = runner
            .recv_timeout(Duration::from_secs(3))
            .expect("timeout finished");
        match ev {
            PluginActionEvent::Finished {
                outcome: PluginActionOutcome::Failed { code, .. },
                ..
            } => assert_eq!(code, "job_timeout"),
            other => panic!("expected job_timeout failure, got {other:?}"),
        }

        runner.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
