//! Pure non-GUI `AppCore` domain actor for `photon-image-manager`.
//!
//! Responsibilities:
//! - Directory listing via `comp-dir-scan::manager` + `comp-open` (0 eager stat on hidden files)
//! - Two-level root_folder / current_folder navigation (`OpenFolder` vs `Navigate`) & breadcrumbs
//! - Instant header-only dimension probing via `comp-image::probe_oriented_dimensions`
//! - Non-GUI file mutations (`Rename`, `CreateFolder`, `Duplicate`, `CopyTo`, `MoveTo`, `Trash`,
//!   `DeletePermanently`) powered by `comp-dir-scan::fs_ops`
//! - Quick Access bookmark management & window focus hooks (`ActivateWindow`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
    Crumb, ManagerCommand, ManagerConfig, ManagerEntry, ManagerEvent, ManagerQuery,
    ManagerSortField, ManagerSortOrder, ManagerState, SelectionInfo, ThumbDiagnostics,
};
use serde_json::json;

pub type RepaintHook = Arc<dyn Fn() + Send + Sync>;
pub type WindowFocusHook = Arc<dyn Fn(Option<String>) + Send + Sync>;
pub type ThumbDiagnosticsSlot = Arc<std::sync::Mutex<ThumbDiagnostics>>;
pub type FavoritesPersistHook = Arc<dyn Fn(&[String]) + Send + Sync>;

#[derive(Debug, Clone)]
pub enum ManagerCoreCustom {
    UiActionComplete,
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
        self.dispatch(env)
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

    fn handle_custom(&mut self, _msg: Self::Custom, _ctx: &RuntimeContext<Self>) {}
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
}
