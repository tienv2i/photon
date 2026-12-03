//! Pure non-GUI `AppCore` domain actor for `photon-image-manager`.
//!
//! Responsibilities:
//! - Directory listing via `comp-dir-scan::manager` + `comp-open` (0 eager stat on hidden files)
//! - Two-level root_folder / current_folder navigation (`OpenFolder` vs `Navigate`) & breadcrumbs
//! - Instant header-only dimension probing via `comp-image::probe_oriented_dimensions`
//! - Non-GUI file mutations (`Rename`, `CreateFolder`, `Duplicate`, `CopyTo`, `MoveTo`, `Trash`,
//!   `DeletePermanently`) powered by `comp-dir-scan::fs_ops`
//! - Quick Access bookmark management & window focus hooks (`ActivateWindow`).

pub mod batch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use batch::{BatchSpec, execute_batch_job};
use comp_dir_scan::browser::{
    BrowserSortField as ScanSortField, SortOrder as ScanSortOrder, list_subdirectories,
    probe_entry_metadata, scan_browser_dir,
};
use comp_dir_scan::fs_ops::{
    copy_file_to_dir, create_folder_safely, delete_file_permanently, duplicate_file_safely,
    move_file_to_dir, move_to_trash, rename_path_safely,
};
use comp_image::{DecodeLimits, probe_oriented_dimensions};
use comp_open::{
    SUPPORTED_IMAGE_SPECS, VirtualEntryRef, all_supported_extensions, decode_uri_or_path,
    is_supported_image_filename,
};
use fw_protocol::{CommandResponse, CommandStatus, Envelope, ProtocolError};
use fw_runtime::{AppCore, RuntimeContext};
use manager_protocol::{
    BatchJobStatus, BatchJobSummary, BatchOutputMode, BatchOutputOptions, Crumb, ManagerCommand,
    ManagerConfig, ManagerEntry, ManagerEvent, ManagerQuery, ManagerSortField, ManagerSortOrder,
    ManagerState, SelectionInfo, ThumbDiagnostics,
};
use serde_json::json;

pub type RepaintHook = Arc<dyn Fn() + Send + Sync>;
pub type WindowFocusHook = Arc<dyn Fn(Option<String>) + Send + Sync>;
pub type ThumbDiagnosticsSlot = Arc<std::sync::Mutex<ThumbDiagnostics>>;
pub type FavoritesPersistHook = Arc<dyn Fn(&[String]) + Send + Sync>;

#[derive(Debug, Clone)]
pub enum ManagerCoreCustom {
    UiActionComplete,
    BatchProgress(BatchJobStatus),
    BatchCompleted(BatchJobSummary),
}

struct PendingBatchJob {
    job_id: u64,
    spec: BatchSpec,
    paths: Vec<String>,
    output: BatchOutputOptions,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct ManagerCoreOptions {
    pub config: ManagerConfig,
    pub thumb_diag: ThumbDiagnosticsSlot,
    pub repaint_hook: Option<RepaintHook>,
    pub focus_hook: Option<WindowFocusHook>,
    pub favorites_hook: Option<FavoritesPersistHook>,
}

impl Default for ManagerCoreOptions {
    fn default() -> Self {
        Self {
            config: ManagerConfig::default(),
            thumb_diag: Arc::new(std::sync::Mutex::new(ThumbDiagnostics::default())),
            repaint_hook: None,
            focus_hook: None,
            favorites_hook: None,
        }
    }
}

pub struct ManagerCore {
    config: ManagerConfig,
    state: ManagerState,
    thumb_diag: ThumbDiagnosticsSlot,
    repaint_hook: Option<RepaintHook>,
    focus_hook: Option<WindowFocusHook>,
    favorites_hook: Option<FavoritesPersistHook>,
    cancel_scan: Arc<AtomicBool>,
    next_seq: u64,
    next_batch_job_id: u64,
    batch_cancel: Option<Arc<AtomicBool>>,
    pending_batch: Option<PendingBatchJob>,
}

impl ManagerCore {
    pub fn with_options(opts: ManagerCoreOptions) -> Self {
        let cfg = opts.config.sanitized();
        let state = ManagerState {
            favorites: cfg.manager.favorites.clone(),
            view_mode: cfg.manager.default_view_mode,
            sort_field: cfg.manager.default_sort_field,
            sort_order: cfg.manager.default_sort_order,
            thumb_size: cfg.manager.default_thumb_size,
            show_hidden: cfg.manager.show_hidden,
            ..Default::default()
        };
        Self {
            config: cfg,
            state,
            thumb_diag: opts.thumb_diag,
            repaint_hook: opts.repaint_hook,
            focus_hook: opts.focus_hook,
            favorites_hook: opts.favorites_hook,
            cancel_scan: Arc::new(AtomicBool::new(false)),
            next_seq: 1,
            next_batch_job_id: 1,
            batch_cancel: None,
            pending_batch: None,
        }
    }

    pub fn new(config: ManagerConfig) -> Self {
        Self::with_options(ManagerCoreOptions {
            config,
            ..Default::default()
        })
    }

    pub fn state(&self) -> &ManagerState {
        &self.state
    }

    pub fn apply_sync_for_replay(&mut self, env: Envelope<ManagerCommand>) -> CommandResponse {
        let resp = self.dispatch(env);
        if let Some(job) = self.pending_batch.take() {
            let summary = execute_batch_job(
                job.job_id,
                &job.spec,
                &job.paths,
                &job.output,
                &job.cancel,
                |_| {},
            );
            self.finish_batch_summary(summary);
        }
        resp
    }

    fn queue_batch_job(
        &mut self,
        spec: BatchSpec,
        paths: Vec<String>,
        output: BatchOutputOptions,
    ) -> Result<u64, ProtocolError> {
        if self.state.active_batch.as_ref().is_some_and(|b| b.running) {
            return Err(ProtocolError::new(
                "batch_busy",
                "another batch operation is already running",
            ));
        }
        if paths.is_empty() {
            return Err(ProtocolError::new(
                "empty_selection",
                "no files provided for batch operation",
            ));
        }
        if output.mode == BatchOutputMode::OutputFolder
            && output
                .output_folder
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
        {
            return Err(ProtocolError::new(
                "missing_output_folder",
                "output_folder is required when output mode is output_folder",
            ));
        }
        let job_id = self.next_batch_job_id;
        self.next_batch_job_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.batch_cancel = Some(cancel.clone());
        let total = paths.len();
        self.state.active_batch = Some(BatchJobStatus {
            job_id,
            action: spec.kind(),
            total,
            eligible: total,
            processed: 0,
            succeeded: 0,
            skipped: 0,
            failed: 0,
            current_file: None,
            running: true,
            cancelled: false,
        });
        self.pending_batch = Some(PendingBatchJob {
            job_id,
            spec,
            paths,
            output,
            cancel,
        });
        Ok(job_id)
    }

    fn finish_batch_summary(&mut self, summary: BatchJobSummary) {
        self.batch_cancel = None;
        self.state.active_batch = None;
        self.state.last_batch_summary = Some(summary);
        let _ = self.refresh_current();
        self.state.revision = self.state.revision.saturating_add(1);
        if let Some(hook) = &self.repaint_hook {
            hook();
        }
    }

    fn resolve_target_path(&self, raw: &str) -> PathBuf {
        let p = decode_uri_or_path(raw).unwrap_or_else(|| PathBuf::from(raw.trim()));
        VirtualEntryRef::parse(&p)
            .map(|vr| vr.container_path().to_path_buf())
            .unwrap_or(p)
    }

    fn reveal_file(&mut self, raw: &str) -> Result<(), ProtocolError> {
        let resolved = self.resolve_target_path(raw);
        if resolved.is_dir() {
            return self.open_target(&resolved.to_string_lossy(), false);
        }
        if !resolved.exists() {
            return Err(ProtocolError::new(
                "not_found",
                format!("file does not exist: {}", resolved.display()),
            ));
        }
        let parent = resolved
            .parent()
            .ok_or_else(|| ProtocolError::new("invalid_path", "file has no parent directory"))?;
        let is_hidden = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'));
        let mut flipped_hidden = false;
        if is_hidden && !self.state.show_hidden {
            self.state.show_hidden = true;
            flipped_hidden = true;
        }
        let parent_str = parent.to_string_lossy();
        if !flipped_hidden
            && self.state.current_folder.as_deref() == Some(parent_str.as_ref())
            && let Some(matched) = self.find_entry_path_for_file(&resolved)
        {
            self.set_selection(vec![matched]);
            self.state.reveal_seq = self.state.reveal_seq.saturating_add(1);
            return Ok(());
        }
        self.open_target(&resolved.to_string_lossy(), false)
    }

    fn find_entry_path_for_file(&self, target: &Path) -> Option<String> {
        let target_str = target.to_string_lossy();
        if let Some(exact) = self
            .state
            .entries
            .iter()
            .find(|e| e.path == target_str.as_ref())
        {
            return Some(exact.path.clone());
        }
        let fname = target.file_name()?.to_string_lossy();
        self.state
            .entries
            .iter()
            .find(|e| e.name == fname.as_ref())
            .map(|e| e.path.clone())
    }

    fn open_target(&mut self, raw: &str, reset_root: bool) -> Result<(), ProtocolError> {
        let resolved = self.resolve_target_path(raw);
        let (dir, preselect) = if resolved.is_file() {
            let parent = resolved
                .parent()
                .ok_or_else(|| ProtocolError::new("invalid_path", "file has no parent directory"))?
                .to_path_buf();
            if resolved
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
                && !self.state.show_hidden
            {
                self.state.show_hidden = true;
            }
            (parent, Some(resolved))
        } else if resolved.is_dir() {
            (resolved, None)
        } else {
            return Err(ProtocolError::new(
                "not_found",
                format!("folder does not exist: {}", resolved.display()),
            ));
        };

        let dir_str = dir.to_string_lossy().into_owned();
        if reset_root || self.state.root_folder.is_none() {
            self.state.root_folder = Some(dir_str.clone());
        } else if let Some(root) = &self.state.root_folder {
            // If user navigated outside current root (e.g. NavigateUp above root), raise root cleanly
            let root_p = Path::new(root);
            if !dir.starts_with(root_p) {
                self.state.root_folder = Some(dir_str.clone());
            }
        }

        self.load_directory(&dir, preselect.as_deref())
    }

    fn load_directory(
        &mut self,
        dir: &Path,
        preselect: Option<&Path>,
    ) -> Result<(), ProtocolError> {
        self.cancel_scan
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let scanned = scan_browser_dir(dir, self.state.show_hidden, true, &self.cancel_scan, |p| {
            is_supported_image_filename(p.as_os_str())
        })
        .map_err(|e| {
            ProtocolError::new("scan_failed", format!("cannot read {}: {e}", dir.display()))
        })?;

        let mut entries: Vec<ManagerEntry> = scanned
            .into_iter()
            .map(|e| ManagerEntry {
                name: e.name,
                path: e.path.to_string_lossy().into_owned(),
                is_dir: e.is_dir,
                is_image: e.is_image,
                size: e.size,
                modified_ms: e.modified_ms,
                kind: e.kind,
            })
            .collect();

        sort_protocol_entries(&mut entries, self.state.sort_field, self.state.sort_order);

        let mut breadcrumbs = Vec::new();
        let mut acc = PathBuf::new();
        for comp in dir.components() {
            acc.push(comp);
            let label = comp.as_os_str().to_string_lossy().into_owned();
            breadcrumbs.push(Crumb {
                name: if label.is_empty() {
                    "/".to_owned()
                } else {
                    label
                },
                path: acc.to_string_lossy().into_owned(),
            });
        }

        self.state.current_folder = Some(dir.to_string_lossy().into_owned());
        self.state.breadcrumbs = breadcrumbs;
        self.state.entries = entries;
        self.state.listing_epoch = self.state.listing_epoch.saturating_add(1);
        self.state.last_error = None;

        if let Some(sel_path) = preselect {
            if let Some(matched) = self.find_entry_path_for_file(sel_path) {
                self.set_selection(vec![matched]);
                self.state.reveal_seq = self.state.reveal_seq.saturating_add(1);
            } else {
                self.set_selection(Vec::new());
            }
        } else {
            // Preserve valid still-existing selected paths after refresh
            let kept: Vec<String> = self
                .state
                .selection
                .iter()
                .filter(|p| self.state.entries.iter().any(|e| &e.path == *p))
                .cloned()
                .collect();
            self.set_selection(kept);
        }
        Ok(())
    }

    fn set_selection(&mut self, paths: Vec<String>) {
        self.state.selection = paths;
        self.state.selection_info = self.compute_selection_info();
    }

    fn compute_selection_info(&self) -> Option<SelectionInfo> {
        let first = self.state.selection.first()?;
        let entry = self.state.entries.iter().find(|e| &e.path == first)?;
        let p = Path::new(&entry.path);
        let (size, modified_ms) = if !entry.is_dir && (entry.size == 0 || entry.modified_ms == 0) {
            probe_entry_metadata(p)
        } else {
            (entry.size, entry.modified_ms)
        };
        let (width, height) = if entry.is_image {
            probe_oriented_dimensions(p, &DecodeLimits::default(), true)
                .map(|[w, h]| (Some(w), Some(h)))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        Some(SelectionInfo {
            name: entry.name.clone(),
            path: entry.path.clone(),
            kind: entry.kind.clone(),
            is_dir: entry.is_dir,
            is_image: entry.is_image,
            size,
            modified_ms,
            width,
            height,
        })
    }

    fn refresh_current(&mut self) -> Result<(), ProtocolError> {
        let Some(cur) = self.state.current_folder.clone() else {
            return Ok(());
        };
        self.load_directory(Path::new(&cur), None)
    }

    fn notify_favorites_changed(&self) {
        if let Some(hook) = &self.favorites_hook {
            hook(&self.state.favorites);
        }
    }
}

fn sort_protocol_entries(
    entries: &mut [ManagerEntry],
    field: ManagerSortField,
    order: ManagerSortOrder,
) {
    let scan_field = match field {
        ManagerSortField::Name => ScanSortField::Name,
        ManagerSortField::Modified => ScanSortField::Modified,
        ManagerSortField::Size => ScanSortField::Size,
        ManagerSortField::Kind => ScanSortField::Kind,
    };
    let scan_order = match order {
        ManagerSortOrder::Asc => ScanSortOrder::Asc,
        ManagerSortOrder::Desc => ScanSortOrder::Desc,
    };
    entries.sort_by(|a, b| {
        struct Adapter<'a>(&'a ManagerEntry);
        impl comp_dir_scan::browser::BrowserEntryLike for Adapter<'_> {
            fn name(&self) -> &str {
                &self.0.name
            }
            fn is_dir(&self) -> bool {
                self.0.is_dir
            }
            fn size(&self) -> u64 {
                self.0.size
            }
            fn modified_ms(&self) -> u64 {
                self.0.modified_ms
            }
            fn kind(&self) -> &str {
                &self.0.kind
            }
        }
        comp_dir_scan::browser::compare_browser_entries(
            &Adapter(a),
            &Adapter(b),
            scan_field,
            scan_order,
        )
    });
}

impl AppCore for ManagerCore {
    type State = ManagerState;
    type Command = ManagerCommand;
    type Query = ManagerQuery;
    type Event = ManagerEvent;
    type Custom = ManagerCoreCustom;

    fn snapshot(&self) -> Self::State {
        self.state.clone()
    }

    fn revision(&self) -> u64 {
        self.state.revision
    }

    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
        let res: Result<(), ProtocolError> = match &envelope.command {
            ManagerCommand::OpenFolder { path } => self.open_target(path, true),
            ManagerCommand::RevealFile { path } => self.reveal_file(path),
            ManagerCommand::Navigate { path } => self.open_target(path, false),
            ManagerCommand::NavigateUp => {
                if let Some(cur) = self.state.current_folder.clone()
                    && let Some(parent) = Path::new(&cur).parent()
                {
                    let parent_str = parent.to_string_lossy().into_owned();
                    self.open_target(&parent_str, false)
                } else {
                    Ok(())
                }
            }
            ManagerCommand::Refresh => self.refresh_current(),
            ManagerCommand::Select { paths } => {
                self.set_selection(paths.clone());
                Ok(())
            }
            ManagerCommand::SetViewMode { mode } => {
                self.state.view_mode = *mode;
                Ok(())
            }
            ManagerCommand::SetSortField { field } => {
                self.state.sort_field = *field;
                sort_protocol_entries(&mut self.state.entries, *field, self.state.sort_order);
                Ok(())
            }
            ManagerCommand::SetSortOrder { order } => {
                self.state.sort_order = *order;
                sort_protocol_entries(&mut self.state.entries, self.state.sort_field, *order);
                Ok(())
            }
            ManagerCommand::SetThumbSize { size } => {
                self.state.thumb_size = *size;
                Ok(())
            }
            ManagerCommand::SetShowHidden { show } => {
                if self.state.show_hidden != *show {
                    self.state.show_hidden = *show;
                    self.refresh_current()
                } else {
                    Ok(())
                }
            }
            ManagerCommand::AddFavorite { path } => {
                let norm = self
                    .resolve_target_path(path)
                    .to_string_lossy()
                    .into_owned();
                if Path::new(&norm).is_dir() && !self.state.favorites.contains(&norm) {
                    self.state.favorites.push(norm);
                    self.notify_favorites_changed();
                }
                Ok(())
            }
            ManagerCommand::RemoveFavorite { path } => {
                let norm = self
                    .resolve_target_path(path)
                    .to_string_lossy()
                    .into_owned();
                self.state.favorites.retain(|p| p != path && p != &norm);
                self.notify_favorites_changed();
                Ok(())
            }
            ManagerCommand::MoveFavorite { path, up } => {
                let norm = self
                    .resolve_target_path(path)
                    .to_string_lossy()
                    .into_owned();
                if let Some(idx) = self
                    .state
                    .favorites
                    .iter()
                    .position(|p| p == path || p == &norm)
                {
                    if *up && idx > 0 {
                        self.state.favorites.swap(idx, idx - 1);
                        self.notify_favorites_changed();
                    } else if !*up && idx + 1 < self.state.favorites.len() {
                        self.state.favorites.swap(idx, idx + 1);
                        self.notify_favorites_changed();
                    }
                }
                Ok(())
            }
            ManagerCommand::RenamePath { path, new_name } => {
                match rename_path_safely(Path::new(path), new_name) {
                    Ok(new_path) => {
                        let new_str = new_path.to_string_lossy().into_owned();
                        let _ = self.refresh_current();
                        self.set_selection(vec![new_str]);
                        Ok(())
                    }
                    Err(e) => Err(ProtocolError::new("rename_failed", e)),
                }
            }
            ManagerCommand::CreateFolder { parent, name } => {
                match create_folder_safely(Path::new(parent), name) {
                    Ok(created) => {
                        let created_str = created.to_string_lossy().into_owned();
                        let _ = self.refresh_current();
                        self.set_selection(vec![created_str]);
                        Ok(())
                    }
                    Err(e) => Err(ProtocolError::new("create_folder_failed", e)),
                }
            }
            ManagerCommand::DuplicatePaths { paths } => {
                let mut created = Vec::new();
                let mut err_res = Ok(());
                for p in paths {
                    match duplicate_file_safely(Path::new(p)) {
                        Ok(new_p) => created.push(new_p.to_string_lossy().into_owned()),
                        Err(e) => {
                            err_res = Err(ProtocolError::new("duplicate_failed", e));
                            break;
                        }
                    }
                }
                if err_res.is_ok() {
                    let _ = self.refresh_current();
                    if !created.is_empty() {
                        self.set_selection(created);
                    }
                }
                err_res
            }
            ManagerCommand::CopyTo { paths, destination } => {
                let dest = Path::new(destination);
                let mut err_res = Ok(());
                for p in paths {
                    if let Err(e) = copy_file_to_dir(Path::new(p), dest, false) {
                        err_res = Err(ProtocolError::new("copy_failed", e));
                        break;
                    }
                }
                if err_res.is_ok() {
                    err_res = self.refresh_current();
                }
                err_res
            }
            ManagerCommand::MoveTo { paths, destination } => {
                let dest = Path::new(destination);
                let mut err_res = Ok(());
                for p in paths {
                    if let Err(e) = move_file_to_dir(Path::new(p), dest, false) {
                        err_res = Err(ProtocolError::new("move_failed", e));
                        break;
                    }
                }
                if err_res.is_ok() {
                    err_res = self.refresh_current();
                }
                err_res
            }
            ManagerCommand::Trash { paths } => {
                let mut err_res = Ok(());
                for p in paths {
                    if let Err(e) = move_to_trash(Path::new(p)) {
                        err_res = Err(ProtocolError::new("trash_failed", e));
                        break;
                    }
                }
                if err_res.is_ok() {
                    err_res = self.refresh_current();
                }
                err_res
            }
            ManagerCommand::DeletePermanently { paths } => {
                let mut err_res = Ok(());
                for p in paths {
                    if let Err(e) = delete_file_permanently(Path::new(p)) {
                        err_res = Err(ProtocolError::new("delete_failed", e));
                        break;
                    }
                }
                if err_res.is_ok() {
                    err_res = self.refresh_current();
                }
                err_res
            }
            ManagerCommand::BatchRotate {
                paths,
                angle,
                output,
            } => self
                .queue_batch_job(
                    BatchSpec::Rotate { angle: *angle },
                    paths.clone(),
                    output.clone(),
                )
                .map(|_| ()),
            ManagerCommand::BatchFlip {
                paths,
                axis,
                output,
            } => self
                .queue_batch_job(
                    BatchSpec::Flip { axis: *axis },
                    paths.clone(),
                    output.clone(),
                )
                .map(|_| ()),
            ManagerCommand::BatchResize {
                paths,
                mode,
                width,
                height,
                resample,
                pad_color_rgba,
                output,
            } => {
                if *width == 0 || *height == 0 {
                    Err(ProtocolError::new(
                        "invalid_dimensions",
                        "width and height must be >= 1",
                    ))
                } else {
                    self.queue_batch_job(
                        BatchSpec::Resize {
                            mode: *mode,
                            width: *width,
                            height: *height,
                            resample: *resample,
                            pad_color_rgba: *pad_color_rgba,
                        },
                        paths.clone(),
                        output.clone(),
                    )
                    .map(|_| ())
                }
            }
            ManagerCommand::BatchCrop {
                paths,
                coord_mode,
                unit,
                x,
                y,
                anchor,
                width,
                height,
                output,
            } => {
                if *width == 0 || *height == 0 {
                    Err(ProtocolError::new(
                        "invalid_dimensions",
                        "crop width and height must be >= 1",
                    ))
                } else {
                    self.queue_batch_job(
                        BatchSpec::Crop {
                            coord_mode: *coord_mode,
                            unit: *unit,
                            x: *x,
                            y: *y,
                            anchor: *anchor,
                            width: *width,
                            height: *height,
                        },
                        paths.clone(),
                        output.clone(),
                    )
                    .map(|_| ())
                }
            }
            ManagerCommand::CancelBatchJob => {
                if let Some(flag) = &self.batch_cancel {
                    flag.store(true, Ordering::Relaxed);
                }
                if let Some(active) = self.state.active_batch.as_mut() {
                    active.cancelled = true;
                }
                Ok(())
            }
            ManagerCommand::SetIoMode { mode } => {
                self.config.cache.io_mode = *mode;
                Ok(())
            }
            ManagerCommand::FocusWindow => {
                self.state.focus_request_seq = self.state.focus_request_seq.saturating_add(1);
                if let Some(hook) = &self.focus_hook {
                    hook(None);
                }
                Ok(())
            }
            ManagerCommand::ActivateWindow { activation_token } => {
                self.state.focus_request_seq = self.state.focus_request_seq.saturating_add(1);
                if let Some(hook) = &self.focus_hook {
                    hook(activation_token.clone());
                }
                Ok(())
            }
            ManagerCommand::DebugUiAction { .. } => Ok(()),
        };

        if let Some(hook) = &self.repaint_hook {
            hook();
        }

        match res {
            Ok(()) => {
                self.state.revision = self.state.revision.saturating_add(1);
                CommandResponse {
                    id: envelope.id,
                    ok: true,
                    status: CommandStatus::Completed,
                    revision: self.state.revision,
                    deduplicated: false,
                    task_id: None,
                    message: None,
                    ui: None,
                    data: None,
                    error: None,
                }
            }
            Err(err) => {
                self.state.last_error = Some(err.clone());
                self.state.revision = self.state.revision.saturating_add(1);
                CommandResponse {
                    id: envelope.id,
                    ok: false,
                    status: CommandStatus::Failed,
                    revision: self.state.revision,
                    deduplicated: false,
                    task_id: None,
                    message: None,
                    ui: None,
                    data: None,
                    error: Some(err),
                }
            }
        }
    }

    fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
        match query {
            ManagerQuery::State => serde_json::to_value(&self.state)
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            ManagerQuery::NormalizedState => serde_json::to_value(self.state.normalized())
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            ManagerQuery::Schema => Ok(manager_protocol::protocol_schemas()),
            ManagerQuery::ListFolders { path } => {
                let subs = list_subdirectories(Path::new(&path), self.state.show_hidden)
                    .unwrap_or_default();
                let folders: Vec<_> = subs
                    .into_iter()
                    .map(|(name, p)| {
                        json!({
                            "name": name,
                            "path": p.to_string_lossy(),
                        })
                    })
                    .collect();
                Ok(json!({ "folders": folders }))
            }
            ManagerQuery::Config => serde_json::to_value(&self.config)
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            ManagerQuery::ThumbDiagnostics => {
                let diag = self
                    .thumb_diag
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                serde_json::to_value(diag)
                    .map_err(|e| ProtocolError::new("serialize_error", e.to_string()))
            }
            ManagerQuery::SupportedFormats => Ok(json!({
                "extensions": all_supported_extensions(),
                "specs": SUPPORTED_IMAGE_SPECS.iter().map(|s| json!({
                    "id": s.id,
                    "extensions": s.extensions,
                })).collect::<Vec<_>>(),
            })),
        }
    }

    fn on_dispatch_done(
        &mut self,
        envelope: &Envelope<Self::Command>,
        response: &CommandResponse,
        ctx: &RuntimeContext<Self>,
    ) {
        if let ManagerCommand::DebugUiAction { target_id, action } = &envelope.command {
            let seq = self.next_seq;
            self.next_seq += 1;
            ctx.emit_event(ManagerEvent::UiActionRequested {
                request_id: envelope.id.clone(),
                target_id: target_id.clone(),
                action: action.clone(),
            });
            let _ = seq;
        }
        if let Some(job) = self.pending_batch.take() {
            let sender = ctx.custom_sender();
            tokio::task::spawn_blocking(move || {
                let summary = execute_batch_job(
                    job.job_id,
                    &job.spec,
                    &job.paths,
                    &job.output,
                    &job.cancel,
                    |status| {
                        let _ = sender.blocking_send(ManagerCoreCustom::BatchProgress(status));
                    },
                );
                let _ = sender.blocking_send(ManagerCoreCustom::BatchCompleted(summary));
            });
        }
        if response.ok {
            let seq = self.next_seq;
            self.next_seq += 1;
            let _ = seq;
            ctx.emit_event(ManagerEvent::StateChanged {
                revision: self.state.revision,
                listing_epoch: self.state.listing_epoch,
            });
        } else if let Some(err) = &response.error {
            ctx.emit_event(ManagerEvent::ErrorRaised {
                revision: self.state.revision,
                error: err.clone(),
            });
        }
    }

    fn handle_custom(&mut self, msg: Self::Custom, ctx: &RuntimeContext<Self>) {
        match msg {
            ManagerCoreCustom::UiActionComplete => {}
            ManagerCoreCustom::BatchProgress(status) => {
                self.state.active_batch = Some(status.clone());
                self.state.revision = self.state.revision.saturating_add(1);
                if let Some(hook) = &self.repaint_hook {
                    hook();
                }
                ctx.emit_event(ManagerEvent::BatchProgress {
                    revision: self.state.revision,
                    status,
                });
            }
            ManagerCoreCustom::BatchCompleted(summary) => {
                self.finish_batch_summary(summary.clone());
                ctx.emit_event(ManagerEvent::BatchCompleted {
                    revision: self.state.revision,
                    summary,
                });
                ctx.emit_event(ManagerEvent::StateChanged {
                    revision: self.state.revision,
                    listing_epoch: self.state.listing_epoch,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fw_protocol::ClientKind;

    #[test]
    fn manager_core_scans_navigates_selects_and_mutates_files() {
        let root = std::env::temp_dir().join(format!("manager-core-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.png"), b"PNGDATA").unwrap();
        std::fs::write(root.join("b.txt"), b"hello").unwrap();

        let mut core = ManagerCore::new(ManagerConfig::default());
        let r = core.dispatch(Envelope::new(
            "1",
            ClientKind::Cli,
            ManagerCommand::OpenFolder {
                path: root.to_string_lossy().into_owned(),
            },
        ));
        assert!(r.ok);
        assert_eq!(core.state().entries.len(), 3);
        assert!(core.state().entries[0].is_dir);
        assert_eq!(core.state().entries[1].name, "a.png");
        assert!(core.state().entries[1].is_image);

        // Create folder + rename
        let cf = core.dispatch(Envelope::new(
            "2",
            ClientKind::Cli,
            ManagerCommand::CreateFolder {
                parent: root.to_string_lossy().into_owned(),
                name: "album2".to_owned(),
            },
        ));
        assert!(cf.ok);
        assert!(root.join("album2").is_dir());

        let ren = core.dispatch(Envelope::new(
            "3",
            ClientKind::Cli,
            ManagerCommand::RenamePath {
                path: root.join("b.txt").to_string_lossy().into_owned(),
                new_name: "notes.txt".to_owned(),
            },
        ));
        assert!(ren.ok);
        assert!(root.join("notes.txt").is_file());

        // Reveal hidden file & fast-path reveal in same folder
        std::fs::write(root.join(".hidden.png"), b"PNGDATA").unwrap();
        let rev_hidden = core.dispatch(Envelope::new(
            "4",
            ClientKind::Cli,
            ManagerCommand::RevealFile {
                path: root.join(".hidden.png").to_string_lossy().into_owned(),
            },
        ));
        assert!(rev_hidden.ok);
        assert!(core.state().show_hidden);
        assert_eq!(
            core.state().selection,
            vec![root.join(".hidden.png").to_string_lossy().into_owned()]
        );
        let epoch_after_hidden = core.state().listing_epoch;
        let seq_after_hidden = core.state().reveal_seq;

        let rev_same = core.dispatch(Envelope::new(
            "5",
            ClientKind::Cli,
            ManagerCommand::RevealFile {
                path: root.join("a.png").to_string_lossy().into_owned(),
            },
        ));
        assert!(rev_same.ok);
        assert_eq!(core.state().listing_epoch, epoch_after_hidden);
        assert_eq!(core.state().reveal_seq, seq_after_hidden + 1);
        assert_eq!(
            core.state().selection,
            vec![root.join("a.png").to_string_lossy().into_owned()]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_operations_filter_formats_and_transform_accurately() {
        use comp_image::{EncodeImageOptions, encode_image_rgba8_with_options};
        use manager_protocol::{
            BatchCropAnchor, BatchCropCoordMode, BatchCropUnit, BatchFlipAxis, BatchResample,
            BatchResizeMode, BatchRotateAngle,
        };

        let root = std::env::temp_dir().join(format!(
            "manager-batch-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("subdir")).unwrap();

        // Create a 20x10 solid red PNG + a 10x20 solid green JPG + incompatible SVG + folder.
        let red_rgba = [220u8, 40, 30, 255].repeat(20 * 10);
        let red_png = encode_image_rgba8_with_options(
            &red_rgba,
            20,
            10,
            "png",
            &EncodeImageOptions::default(),
        )
        .unwrap();
        let png_path = root.join("wide.png");
        std::fs::write(&png_path, &red_png).unwrap();

        let green_rgba = [30u8, 200, 50, 255].repeat(10 * 20);
        let green_jpg = encode_image_rgba8_with_options(
            &green_rgba,
            10,
            20,
            "jpg",
            &EncodeImageOptions::default(),
        )
        .unwrap();
        let jpg_path = root.join("tall.jpg");
        std::fs::write(&jpg_path, &green_jpg).unwrap();

        let svg_path = root.join("vector.svg");
        std::fs::write(&svg_path, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();

        let mixed = vec![
            png_path.to_string_lossy().into_owned(),
            jpg_path.to_string_lossy().into_owned(),
            svg_path.to_string_lossy().into_owned(),
            root.join("subdir").to_string_lossy().into_owned(),
        ];

        let mut core = ManagerCore::new(ManagerConfig::default());
        core.apply_sync_for_replay(Envelope::new(
            "open",
            ClientKind::Cli,
            ManagerCommand::OpenFolder {
                path: root.to_string_lossy().into_owned(),
            },
        ));

        // 1. Batch Rotate 90° CW (OverwriteWithBackup): 2 eligible, 2 skipped (.svg + dir).
        let r_rot = core.apply_sync_for_replay(Envelope::new(
            "rot",
            ClientKind::Cli,
            ManagerCommand::BatchRotate {
                paths: mixed.clone(),
                angle: BatchRotateAngle::Cw90,
                output: BatchOutputOptions {
                    mode: BatchOutputMode::OverwriteWithBackup,
                    ..Default::default()
                },
            },
        ));
        assert!(r_rot.ok);
        let sum = core.state().last_batch_summary.as_ref().unwrap();
        assert_eq!((sum.succeeded, sum.skipped, sum.failed), (2, 2, 0));
        assert!(root.join("wide.png.bak").is_file());
        assert_eq!(
            probe_oriented_dimensions(&png_path, &DecodeLimits::default(), true).unwrap(),
            [10, 20]
        );
        assert_eq!(
            probe_oriented_dimensions(&jpg_path, &DecodeLimits::default(), true).unwrap(),
            [20, 10]
        );

        // 2. Batch Flip Horizontal (SaveAlongside)
        let r_flip = core.apply_sync_for_replay(Envelope::new(
            "flip",
            ClientKind::Cli,
            ManagerCommand::BatchFlip {
                paths: vec![png_path.to_string_lossy().into_owned()],
                axis: BatchFlipAxis::Horizontal,
                output: BatchOutputOptions {
                    mode: BatchOutputMode::SaveAlongside,
                    ..Default::default()
                },
            },
        ));
        assert!(r_flip.ok);
        assert!(root.join("wide_flipped.png").is_file());

        // 3. Batch Resize PadKeepAspect (20x20 with blue #1020FF fill) -> OutputFolder
        let out_dir = root.join("padded_out");
        let r_res = core.apply_sync_for_replay(Envelope::new(
            "res",
            ClientKind::Cli,
            ManagerCommand::BatchResize {
                paths: vec![png_path.to_string_lossy().into_owned()],
                mode: BatchResizeMode::PadKeepAspect,
                width: 20,
                height: 20,
                resample: BatchResample::Nearest,
                pad_color_rgba: [0x10, 0x20, 0xFF, 0xFF],
                output: BatchOutputOptions {
                    mode: BatchOutputMode::OutputFolder,
                    output_folder: Some(out_dir.to_string_lossy().into_owned()),
                    jpeg_quality: 94,
                },
            },
        ));
        assert!(r_res.ok);
        let padded_file = out_dir.join("wide.png");
        assert_eq!(
            probe_oriented_dimensions(&padded_file, &DecodeLimits::default(), true).unwrap(),
            [20, 20]
        );

        // 4. Batch Crop (Anchor Center 6x6 + X/Y 2,2 4x4)
        let r_crop_anchor = core.apply_sync_for_replay(Envelope::new(
            "crop-a",
            ClientKind::Cli,
            ManagerCommand::BatchCrop {
                paths: vec![padded_file.to_string_lossy().into_owned()],
                coord_mode: BatchCropCoordMode::Anchor,
                unit: BatchCropUnit::Pixels,
                x: 0,
                y: 0,
                anchor: BatchCropAnchor::Center,
                width: 6,
                height: 6,
                output: BatchOutputOptions {
                    mode: BatchOutputMode::SaveAlongside,
                    ..Default::default()
                },
            },
        ));
        assert!(r_crop_anchor.ok);
        assert_eq!(
            probe_oriented_dimensions(
                &out_dir.join("wide_cropped.png"),
                &DecodeLimits::default(),
                true
            )
            .unwrap(),
            [6, 6]
        );

        let r_crop_xy = core.apply_sync_for_replay(Envelope::new(
            "crop-xy",
            ClientKind::Cli,
            ManagerCommand::BatchCrop {
                paths: vec![padded_file.to_string_lossy().into_owned()],
                coord_mode: BatchCropCoordMode::Xy,
                unit: BatchCropUnit::Pixels,
                x: 2,
                y: 2,
                anchor: BatchCropAnchor::TopLeft,
                width: 4,
                height: 4,
                output: BatchOutputOptions {
                    mode: BatchOutputMode::SaveAlongside,
                    ..Default::default()
                },
            },
        ));
        assert!(r_crop_xy.ok);
        assert_eq!(
            probe_oriented_dimensions(
                &out_dir.join("wide_cropped_1.png"),
                &DecodeLimits::default(),
                true
            )
            .unwrap(),
            [4, 4]
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
