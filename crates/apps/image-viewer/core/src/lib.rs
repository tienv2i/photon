//! Authoritative `ViewerCore` domain state machine, zero-wait single-file open,
//! cooperative background `name-first` sibling scan, adaptive `VolumeIoGate`, and
//! bounded directional prefetch.
//!
//! Shared identically by both `viewer-headless` and `viewer-gui` (`0%` GUI dependencies).

pub mod edit;
pub mod io_admission;
pub mod plugin_host;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use comp_dir_scan::{
    ScanError, ScanOptions, ScannedFile, compare_natural_paths, scan_image_files_batched,
};
use comp_image::{
    DecodeBudget, DecodeLimits, DecodedImage, ImageCodecError, decode_image_with_budget,
    enumerate_container_entries, probe_oriented_dimensions,
};
use comp_open::{
    ResolvedOpenPlan, SUPPORTED_IMAGE_SPECS, VirtualEntryRef, decode_uri_or_path,
    is_supported_container_path, is_supported_image_filename, resolve_open_paths,
    viewer_desktop_mime_string,
};
use fw_protocol::{
    CommandResponse, ERR_INVALID_REQUEST, ERR_NOT_READY, ERR_UNSUPPORTED, Envelope, ProtocolError,
};
use fw_runtime::{AppCore, RuntimeContext};
use io_admission::{BackgroundWorkKind, VolumeIoGate};
use plugin_host::{PluginHost, PluginTick};
use tokio::sync::{Notify, watch};
use viewer_protocol::MAX_SNAPSHOT_BYTES;
use viewer_protocol::{
    FilmstripDiagnostics, ImageSummary, LoadStatus, PluginJobStatus, PluginRegionEntry,
    RegionToolState, ViewerCommand, ViewerConfig, ViewerEditRequest, ViewerEvent,
    ViewerExportRequest, ViewerPluginActionRequest, ViewerPluginPanelState, ViewerPrintRequest,
    ViewerQuery, ViewerState, ViewerViewMode, ViewportDiagnostics, dual_spread_slots,
    plugin_contrib_id, protocol_schemas, step_dual_spread_index,
};

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 64.0;
pub const MIN_MANHWA_ZOOM: f32 = 0.2;
pub const MAX_MANHWA_ZOOM: f32 = 6.0;

/// Pluggable directory scanner so deterministic tests can hold enumeration behind a barrier
/// while proving that the foreground main image decodes and renders with zero scan wait.
pub trait DirectoryScanner: Send + Sync {
    fn scan_siblings(&self, dir: &Path, cancel: &AtomicBool)
    -> Result<Vec<ScannedFile>, ScanError>;
}

pub struct RealDirectoryScanner;

impl DirectoryScanner for RealDirectoryScanner {
    fn scan_siblings(
        &self,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<ScannedFile>, ScanError> {
        scan_image_files_batched(
            dir,
            ScanOptions::default(),
            cancel,
            is_supported_image_filename,
            |_| {},
        )
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistEntry {
    pub id: u64,
    pub path: PathBuf,
    pub display_path: String,
}

#[derive(Debug, Clone)]
pub struct ActiveDecodedFrame {
    pub content_generation: u64,
    pub revision: u64,
    pub item_id: Option<u64>,
    pub path: String,
    pub decode_ms: f64,
    pub image: DecodedImage,
}

#[derive(Clone)]
pub struct SharedFrameStore {
    tx: Arc<watch::Sender<Option<ActiveDecodedFrame>>>,
    rx: watch::Receiver<Option<ActiveDecodedFrame>>,
}

impl SharedFrameStore {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(None);
        Self {
            tx: Arc::new(tx),
            rx,
        }
    }

    pub fn publish(&self, frame: Option<ActiveDecodedFrame>) {
        let _ = self.tx.send(frame);
    }

    pub fn latest(&self) -> Option<ActiveDecodedFrame> {
        self.rx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<ActiveDecodedFrame>> {
        self.rx.clone()
    }
}

impl Default for SharedFrameStore {
    fn default() -> Self {
        Self::new()
    }
}

const READER_MAX_CACHED_PAGES: usize = 10;
const READER_MAX_CACHE_BYTES: usize = 192 * 1024 * 1024;

#[derive(Debug, Default)]
struct ReaderHubInner {
    collection_epoch: u64,
    dimensions: HashMap<u64, [u32; 2]>,
    frames: HashMap<u64, Arc<ActiveDecodedFrame>>,
    lru_order: VecDeque<u64>,
    lru_bytes: usize,
    demanded_ids: Vec<u64>,
}

/// Shared multi-page frame & probed-dimension hub for Dual (Manga) & Vertical (Manhwa) modes.
/// Leaves `SharedFrameStore` and `Single` view mode untouched (`0` extra allocations when unused).
#[derive(Clone)]
pub struct SharedReaderHub {
    inner: Arc<RwLock<ReaderHubInner>>,
    revision: Arc<AtomicU64>,
    demand_notify: Arc<Notify>,
}

impl Default for SharedReaderHub {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedReaderHub {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(ReaderHubInner::default())),
            revision: Arc::new(AtomicU64::new(0)),
            demand_notify: Arc::new(Notify::new()),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn reset_collection(&self, epoch: u64) {
        if let Ok(mut g) = self.inner.write() {
            g.collection_epoch = epoch;
            g.dimensions.clear();
            g.frames.clear();
            g.lru_order.clear();
            g.lru_bytes = 0;
            g.demanded_ids.clear();
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn record_dimension(&self, epoch: u64, item_id: u64, dims: [u32; 2]) {
        if let Ok(mut g) = self.inner.write()
            && (g.collection_epoch == epoch || g.collection_epoch == 0)
        {
            g.collection_epoch = epoch;
            if g.dimensions.insert(item_id, dims) != Some(dims) {
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub fn record_dimensions_batch(&self, epoch: u64, items: &[(u64, [u32; 2])]) {
        if items.is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.write()
            && g.collection_epoch == epoch
        {
            let mut changed = false;
            for &(id, dims) in items {
                if g.dimensions.insert(id, dims) != Some(dims) {
                    changed = true;
                }
            }
            if changed {
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub fn insert_frame(&self, epoch: u64, frame: Arc<ActiveDecodedFrame>) {
        let Some(item_id) = frame.item_id else {
            return;
        };
        if let Ok(mut g) = self.inner.write() {
            if g.collection_epoch != epoch && g.collection_epoch != 0 {
                return;
            }
            g.collection_epoch = epoch;
            let dims = [frame.image.width, frame.image.height];
            g.dimensions.insert(item_id, dims);
            let frame_bytes = frame.image.rgba8.len().max(64);
            if let Some(old) = g.frames.remove(&item_id) {
                g.lru_bytes = g.lru_bytes.saturating_sub(old.image.rgba8.len().max(64));
                g.lru_order.retain(|id| *id != item_id);
            }
            while g.frames.len() >= READER_MAX_CACHED_PAGES
                || (g.lru_bytes + frame_bytes > READER_MAX_CACHE_BYTES && !g.frames.is_empty())
            {
                let evict_pos = g
                    .lru_order
                    .iter()
                    .position(|id| !g.demanded_ids.contains(id))
                    .unwrap_or(0);
                let Some(evict_id) = g.lru_order.remove(evict_pos) else {
                    break;
                };
                if let Some(removed) = g.frames.remove(&evict_id) {
                    g.lru_bytes = g
                        .lru_bytes
                        .saturating_sub(removed.image.rgba8.len().max(64));
                }
            }
            g.lru_bytes += frame_bytes;
            g.frames.insert(item_id, frame);
            g.lru_order.push_back(item_id);
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn get_frame(&self, epoch: u64, item_id: u64) -> Option<Arc<ActiveDecodedFrame>> {
        let g = self.inner.read().ok()?;
        if g.collection_epoch != epoch {
            return None;
        }
        g.frames.get(&item_id).cloned()
    }

    pub fn has_frame_or_dims(&self, epoch: u64, item_id: u64) -> (bool, bool) {
        if let Ok(g) = self.inner.read()
            && g.collection_epoch == epoch
        {
            return (
                g.frames.contains_key(&item_id),
                g.dimensions.contains_key(&item_id),
            );
        }
        (false, false)
    }

    pub fn dimensions_for_ids(&self, epoch: u64, item_ids: &[u64]) -> Vec<Option<[u32; 2]>> {
        let Ok(g) = self.inner.read() else {
            return vec![None; item_ids.len()];
        };
        if g.collection_epoch != epoch {
            return vec![None; item_ids.len()];
        }
        item_ids
            .iter()
            .map(|id| g.dimensions.get(id).copied())
            .collect()
    }

    pub fn set_demanded_items(&self, epoch: u64, item_ids: &[u64]) {
        let capped: Vec<u64> = item_ids.iter().copied().take(12).collect();
        let should_notify = if let Ok(mut g) = self.inner.write() {
            if g.collection_epoch != epoch || g.demanded_ids == capped {
                false
            } else {
                g.demanded_ids = capped;
                true
            }
        } else {
            false
        };
        if should_notify {
            self.demand_notify.notify_one();
        }
    }

    pub fn demanded_items(&self, epoch: u64) -> Vec<u64> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        if g.collection_epoch != epoch {
            Vec::new()
        } else {
            g.demanded_ids.clone()
        }
    }
}

#[derive(Debug)]
pub enum ViewerCustomMsg {
    DecodeCompleted {
        job_id: u64,
        item_id: u64,
        path: PathBuf,
        display_path: String,
        elapsed_ms: f64,
        volume_id: u64,
        result: Result<DecodedImage, ImageCodecError>,
    },
    DirectoryScanCompleted {
        collection_epoch: u64,
        anchor_item_id: u64,
        anchor_path: PathBuf,
        anchor_display: String,
        result: Result<Vec<ScannedFile>, String>,
    },
    PrefetchCompleted {
        collection_epoch: u64,
        path: PathBuf,
        image: DecodedImage,
    },
    ReaderDimensionsProbed {
        collection_epoch: u64,
        dims: Vec<(u64, [u32; 2])>,
    },
    ReaderPageDecoded {
        collection_epoch: u64,
        item_id: u64,
        display_path: String,
        elapsed_ms: f64,
        volume_id: u64,
        result: Result<DecodedImage, ImageCodecError>,
    },
    ReaderDemandTick,
    /// One non-blocking plugin job tick (progress or terminal outcome).
    PluginTick {
        tick: PluginTick,
    },
}

pub type ContentSettledHook = Arc<dyn Fn(u64, Option<&ProtocolError>) + Send + Sync>;
pub type WindowFocusHook = Arc<dyn Fn(Option<String>) + Send + Sync>;
pub type RepaintHook = Arc<dyn Fn() + Send + Sync>;
pub type FilmstripDiagnosticsSlot = Arc<RwLock<FilmstripDiagnostics>>;
pub type ViewportDiagnosticsSlot = Arc<RwLock<ViewportDiagnostics>>;
pub type GpuMaxTextureSideSlot = Arc<AtomicU32>;

pub struct ViewerCoreOptions {
    pub config: ViewerConfig,
    pub limits_override: Option<DecodeLimits>,
    pub io_gate: Arc<VolumeIoGate>,
    pub scanner: Arc<dyn DirectoryScanner>,
    pub filmstrip_diag: Option<FilmstripDiagnosticsSlot>,
    pub viewport_diag: Option<ViewportDiagnosticsSlot>,
    pub gpu_max_texture_side: Option<GpuMaxTextureSideSlot>,
    pub focus_hook: Option<WindowFocusHook>,
    pub reader_hub: Option<SharedReaderHub>,
    pub repaint_hook: Option<RepaintHook>,
    /// Cache/state root used for lazily-created plugin snapshots.
    pub plugin_snapshot_root: Option<PathBuf>,
}

impl Default for ViewerCoreOptions {
    fn default() -> Self {
        let config = ViewerConfig::default();
        let io_gate = VolumeIoGate::new(config.io.clone());
        Self {
            config,
            limits_override: None,
            io_gate,
            scanner: Arc::new(RealDirectoryScanner),
            filmstrip_diag: None,
            viewport_diag: None,
            gpu_max_texture_side: None,
            focus_hook: None,
            reader_hub: None,
            repaint_hook: None,
            plugin_snapshot_root: None,
        }
    }
}

struct PendingDecodeJob {
    job_id: u64,
    item_id: u64,
    path: PathBuf,
    display_path: String,
}

struct PendingPluginJob {
    request: ViewerPluginActionRequest,
    materials: viewer_protocol::plugin::PluginActionMaterials,
    source_file_path: Option<PathBuf>,
    content_generation: u64,
}

struct PendingScanJob {
    collection_epoch: u64,
    anchor_item_id: u64,
    anchor_path: PathBuf,
    anchor_display: String,
    parent_dir: PathBuf,
    cancel: Arc<AtomicBool>,
}

pub struct ViewerCore {
    state: ViewerState,
    entries: Vec<PlaylistEntry>,
    next_item_id: u64,
    config: ViewerConfig,
    limits: DecodeLimits,
    io_gate: Arc<VolumeIoGate>,
    scanner: Arc<dyn DirectoryScanner>,
    filmstrip_diag: Option<FilmstripDiagnosticsSlot>,
    viewport_diag: Option<ViewportDiagnosticsSlot>,
    gpu_max_texture_side: Option<GpuMaxTextureSideSlot>,
    frames: SharedFrameStore,
    reader_hub: SharedReaderHub,
    latest_job_id: Arc<AtomicU64>,
    pending_decode: Option<PendingDecodeJob>,
    pending_scan: Option<PendingScanJob>,
    active_scan_cancel: Option<Arc<AtomicBool>>,
    prefetch_cancel: Option<Arc<AtomicBool>>,
    prefetch_slot: Option<(u64, PathBuf, DecodedImage)>,
    pending_prefetch_target: Option<(u64, PathBuf)>,
    reader_listener_spawned: bool,
    reader_probe_inflight: bool,
    reader_probed_ids: HashSet<u64>,
    active_reader_decodes: HashSet<u64>,
    reader_shutdown: Arc<AtomicBool>,
    nav_step_dir: isize,
    stale_drops: u64,
    on_content_settled: Option<ContentSettledHook>,
    focus_hook: Option<WindowFocusHook>,
    repaint_hook: Option<RepaintHook>,
    /// Lazy plugin registry + region job coordinator (`None` overhead until used).
    plugins: PluginHost,
    plugin_snapshot_root: PathBuf,
    /// Pending plugin action assembled during dispatch (snapshot crop runs off-thread if needed).
    pending_plugin_job: Option<PendingPluginJob>,
    plugin_tick_inflight: bool,
    next_region_seq: u64,
}

impl Drop for ViewerCore {
    fn drop(&mut self) {
        self.plugins.reset_for_image_change();
        self.reader_shutdown.store(true, Ordering::Relaxed);
        self.reader_hub.demand_notify.notify_waiters();
        self.cancel_background_work();
        self.io_gate.mark_shutting_down();
    }
}

impl ViewerCore {
    pub fn new(
        limits: DecodeLimits,
        frames: SharedFrameStore,
        on_content_settled: Option<ContentSettledHook>,
    ) -> Self {
        let opts = ViewerCoreOptions {
            limits_override: Some(limits),
            ..ViewerCoreOptions::default()
        };
        Self::with_options(opts, frames, on_content_settled)
    }

    pub fn with_options(
        opts: ViewerCoreOptions,
        frames: SharedFrameStore,
        on_content_settled: Option<ContentSettledHook>,
    ) -> Self {
        let config = opts.config.sanitized();
        let limits = opts.limits_override.unwrap_or(DecodeLimits {
            max_file_bytes: config.decode.max_file_bytes,
            max_dimension: config.decode.max_dimension,
            max_pixels: config.decode.max_pixels,
        });
        let initial_state = ViewerState {
            view_mode: config.reader.default_view_mode,
            manga_rtl: config.reader.manga_rtl,
            manga_cover_separate: config.reader.manga_cover_separate,
            manga_page_gap_pt: config.reader.manga_page_gap_pt,
            manhwa_fit_mode: config.reader.manhwa_fit_mode,
            plugin_catalog: None,
            ..ViewerState::default()
        };
        Self {
            state: initial_state,
            entries: Vec::new(),
            next_item_id: 1,
            config,
            limits,
            io_gate: opts.io_gate,
            scanner: opts.scanner,
            filmstrip_diag: opts.filmstrip_diag,
            viewport_diag: opts.viewport_diag,
            gpu_max_texture_side: opts.gpu_max_texture_side,
            frames,
            reader_hub: opts.reader_hub.unwrap_or_default(),
            latest_job_id: Arc::new(AtomicU64::new(0)),
            pending_decode: None,
            pending_scan: None,
            active_scan_cancel: None,
            prefetch_cancel: None,
            prefetch_slot: None,
            pending_prefetch_target: None,
            reader_listener_spawned: false,
            reader_probe_inflight: false,
            reader_probed_ids: HashSet::new(),
            active_reader_decodes: HashSet::new(),
            reader_shutdown: Arc::new(AtomicBool::new(false)),
            nav_step_dir: 1,
            stale_drops: 0,
            on_content_settled,
            focus_hook: opts.focus_hook,
            repaint_hook: opts.repaint_hook,
            plugins: PluginHost::new(
                opts.plugin_snapshot_root
                    .clone()
                    .unwrap_or_else(std::env::temp_dir),
            ),
            plugin_snapshot_root: opts.plugin_snapshot_root.unwrap_or_else(std::env::temp_dir),
            pending_plugin_job: None,
            plugin_tick_inflight: false,
            next_region_seq: 0,
        }
    }

    pub fn reader_hub(&self) -> &SharedReaderHub {
        &self.reader_hub
    }

    fn reset_reader_tracking(&mut self) {
        self.reader_probed_ids.clear();
        self.active_reader_decodes.clear();
        self.reader_probe_inflight = false;
        self.reader_hub
            .reset_collection(self.state.collection_epoch);
    }

    fn entry_dimensions(&self) -> Vec<Option<[u32; 2]>> {
        let ids: Vec<u64> = self.entries.iter().map(|e| e.id).collect();
        self.reader_hub
            .dimensions_for_ids(self.state.collection_epoch, &ids)
    }

    fn trigger_repaint_hook(&self) {
        if let Some(hook) = &self.repaint_hook {
            hook();
        }
    }

    pub fn stale_drops(&self) -> u64 {
        self.stale_drops
    }

    pub fn state(&self) -> &ViewerState {
        &self.state
    }

    pub fn entries(&self) -> &[PlaylistEntry] {
        &self.entries
    }

    pub fn io_gate(&self) -> &Arc<VolumeIoGate> {
        &self.io_gate
    }

    fn alloc_item_id(&mut self) -> u64 {
        let id = self.next_item_id;
        self.next_item_id += 1;
        id
    }

    fn cancel_scan(&mut self) {
        if let Some(c) = self.active_scan_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.pending_scan = None;
        self.state.scan_in_progress = false;
    }

    fn cancel_prefetch(&mut self) {
        if let Some(c) = self.prefetch_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.pending_prefetch_target = None;
    }

    fn cancel_background_work(&mut self) {
        self.cancel_scan();
        self.cancel_prefetch();
    }

    fn sync_playlist_projection(&mut self) {
        self.state.playlist = self
            .entries
            .iter()
            .map(|e| e.display_path.clone())
            .collect();
        self.state.item_ids = self.entries.iter().map(|e| e.id).collect();
    }

    fn schedule_decode(&mut self, entry: &PlaylistEntry) -> u64 {
        let job_id = self.latest_job_id.fetch_add(1, Ordering::SeqCst) + 1;
        self.state.active_item_id = Some(entry.id);
        self.state.current_path = Some(entry.display_path.clone());
        self.state.load_status = LoadStatus::Loading;
        self.state.image_info = None;
        self.state.last_error = None;
        self.pending_decode = Some(PendingDecodeJob {
            job_id,
            item_id: entry.id,
            path: entry.path.clone(),
            display_path: entry.display_path.clone(),
        });
        job_id
    }

    fn schedule_neighbor_prefetch_if_eligible(&mut self) {
        self.pending_prefetch_target = None;
        if self.entries.len() <= 1 || self.state.load_status != LoadStatus::Ready {
            return;
        }
        let Some(cur_idx) = self.state.current_index else {
            return;
        };
        let len = self.entries.len();
        let next_idx = if self.nav_step_dir >= 0 {
            (cur_idx + 1) % len
        } else if cur_idx == 0 {
            len - 1
        } else {
            cur_idx - 1
        };
        if next_idx == cur_idx {
            return;
        }
        let target_path = self.entries[next_idx].path.clone();
        if let Some((epoch, cached_path, _)) = &self.prefetch_slot
            && *epoch == self.state.collection_epoch
            && cached_path == &target_path
        {
            return;
        }
        if self.io_gate.allows_prefetch(&target_path) {
            self.pending_prefetch_target = Some((self.state.collection_epoch, target_path));
        }
    }

    /// `true` when the active playlist entry lives inside a `.cbz`/`.zip`/`.pdf` container.
    /// Virtual entries never expose a filesystem path to plugins; snapshots only.
    pub fn current_entry_is_virtual(&self) -> bool {
        self.state
            .current_path
            .as_deref()
            .is_some_and(|p| VirtualEntryRef::parse(std::path::Path::new(p)).is_some())
    }

    /// Full-resolution RGBA8 of the active frame, including the current view transform.
    ///
    /// Uses `pyramid[0]` for Tier-2 (Tiled LOD) images and the overview buffer otherwise, so an
    /// export never silently downgrades a huge image. Returns `None` until the frame for the
    /// current `content_generation` is published.
    pub fn edit_source(&self) -> Option<edit::EditSource> {
        let frame = self.frames.latest()?;
        if frame.content_generation != self.state.content_generation {
            return None;
        }
        let (width, height, rgba8) = if let Some(full) = frame
            .image
            .pyramid
            .as_deref()
            .and_then(|levels| levels.first())
        {
            (
                full.width.max(1),
                full.height.max(1),
                full.rgba8.as_ref().clone(),
            )
        } else {
            (
                frame.image.overview_width.max(1),
                frame.image.overview_height.max(1),
                frame.image.rgba8.as_ref().clone(),
            )
        };
        Some(
            edit::EditSource::new(width, height, rgba8).with_view_transform(
                self.state.rotation_deg,
                self.state.flip_h,
                self.state.flip_v,
            ),
        )
    }

    fn execute_save_in_place(
        &mut self,
        request_id: String,
        color: Option<&comp_image::ColorAdjustParams>,
    ) -> CommandResponse {
        let Some(source) = self.edit_source() else {
            return CommandResponse::failed(
                request_id,
                self.state.revision,
                ProtocolError::new(ERR_NOT_READY, "image content is not ready"),
            );
        };
        let Some(path_str) = self.state.current_path.clone() else {
            return CommandResponse::failed(
                request_id,
                self.state.revision,
                ProtocolError::new(ERR_NOT_READY, "no active file"),
            );
        };
        let path = PathBuf::from(&path_str);
        if VirtualEntryRef::is_virtual(&path) {
            return CommandResponse::failed(
                request_id,
                self.state.revision,
                ProtocolError::new(
                    ERR_INVALID_REQUEST,
                    "cannot overwrite archive/PDF entry in place",
                ),
            );
        }
        let has_color = color.is_some_and(|p| !p.is_identity());
        if !has_color
            && self.state.edit.stack.is_empty()
            && self.state.rotation_deg == 0
            && !self.state.flip_h
            && !self.state.flip_v
        {
            return CommandResponse::failed(
                request_id,
                self.state.revision,
                ProtocolError::new(ERR_INVALID_REQUEST, "no pending edits to save"),
            );
        }
        match edit::save_edited_in_place(&source, &path, &self.state.edit.stack, color) {
            Ok((w, h)) => {
                self.state.edit.stack.clear();
                self.state.edit.redo.clear();
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                self.refresh_edit_state();
                if let Some(idx) = self.state.current_index
                    && let Some(entry) = self.entries.get(idx).cloned()
                {
                    self.schedule_decode(&entry);
                }
                let mut resp = CommandResponse::completed(request_id, self.state.revision);
                resp.message = Some(format!("saved:{path_str} ({w}x{h})"));
                resp.data = Some(serde_json::json!({
                    "path": path_str,
                    "width": w,
                    "height": h,
                    "edit": self.state.edit,
                }));
                resp
            }
            Err(message) => CommandResponse::failed(
                request_id,
                self.state.revision,
                ProtocolError::new("io_error", message),
            ),
        }
    }

    /// Fold the committed Quick Edit stack into an export request.
    ///
    /// Export renders *the image the user is looking at*, so the committed stack is always the
    /// base and whatever the caller adds (`viewerctl export --rotate 90`, a staged panel draft)
    /// is appended on top. Callers therefore never have to know the committed stack, and a GUI
    /// that only sends its staged draft can never drop applied steps.
    pub(crate) fn effective_export_request(
        &self,
        request: ViewerExportRequest,
    ) -> ViewerExportRequest {
        ViewerExportRequest {
            edits: self.merge_committed_edits(request.edits),
            ..request
        }
    }

    /// [`Self::effective_export_request`] for the print/PDF path.
    pub(crate) fn effective_print_request(
        &self,
        request: ViewerPrintRequest,
    ) -> ViewerPrintRequest {
        ViewerPrintRequest {
            edits: self.merge_committed_edits(request.edits),
            ..request
        }
    }

    fn merge_committed_edits(&self, extra: ViewerEditRequest) -> ViewerEditRequest {
        let mut ops = self.state.edit.stack.clone();
        ops.extend(extra.ops);
        ViewerEditRequest {
            ops,
            include_view_transform: extra.include_view_transform,
            include_color_adjust: extra.include_color_adjust,
            color: extra.color,
        }
        .sanitized()
    }

    /// Recompute the Quick Edit preview size + bump the texture-cache revision.
    fn refresh_edit_state(&mut self) {
        if let Some(source) = self.edit_source() {
            edit::refresh_edit_state(&mut self.state.edit, &source);
        } else {
            self.state.edit.revision = self.state.edit.revision.wrapping_add(1);
        }
        self.state.revision += 1;
    }

    fn current_source_file_path(&self) -> Option<PathBuf> {
        if self.current_entry_is_virtual() {
            return None;
        }
        self.state.current_path.as_deref().and_then(|raw| {
            if raw.contains("://") {
                None
            } else {
                Some(PathBuf::from(raw))
            }
        })
    }

    /// Drop plugin overlays, panel outputs, and any in-flight job (image/page change, close).
    pub(crate) fn clear_plugin_state(&mut self) {
        self.pending_plugin_job = None;
        self.plugins.reset_for_image_change();
        if self.state.plugin_panels.is_empty()
            && self.state.active_region_panel_id.is_none()
            && self.state.active_plugin_job.is_none()
            && self.state.plugin_inspector_sections.is_empty()
            && self.state.region_tool.is_inactive()
        {
            return;
        }
        self.state.plugin_panels.clear();
        self.state.active_region_panel_id = None;
        self.state.active_plugin_job = None;
        self.state.plugin_inspector_sections.clear();
        self.state.region_tool = RegionToolState::Inactive;
    }

    fn split_panel_unique_id(unique_id: &str) -> Option<(String, String)> {
        let rest = unique_id.strip_prefix("plugin:")?;
        let (plugin_id, panel_id) = rest.split_once(':')?;
        if plugin_id.is_empty() || panel_id.is_empty() {
            return None;
        }
        Some((plugin_id.to_owned(), panel_id.to_owned()))
    }

    fn ensure_panel_state_mut(
        &mut self,
        unique_id: &str,
        plugin_id: &str,
        panel_id: &str,
    ) -> &mut ViewerPluginPanelState {
        self.state
            .plugin_panels
            .entry(unique_id.to_owned())
            .or_insert_with(|| ViewerPluginPanelState {
                unique_id: unique_id.to_owned(),
                plugin_id: plugin_id.to_owned(),
                panel_id: panel_id.to_owned(),
                ..ViewerPluginPanelState::default()
            })
    }

    fn resolve_panel_ids_for_request(
        &self,
        req: &ViewerPluginActionRequest,
    ) -> Option<(String, String)> {
        if let Some(pid) = req
            .panel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some((pid.to_owned(), plugin_contrib_id(&req.plugin_id, pid)));
        }
        if let Some(catalog) = self.plugins.catalog()
            && let Some(plugin) = catalog.find(&req.plugin_id)
        {
            let matched = plugin
                .contributions
                .sidebar_panels
                .iter()
                .find(|panel| panel.region_action_id.as_deref() == Some(req.action_id.as_str()))
                .or_else(|| {
                    if req.region.is_some() {
                        plugin.contributions.sidebar_panels.first()
                    } else {
                        None
                    }
                });
            if let Some(panel) = matched {
                return Some((
                    panel.id.clone(),
                    plugin_contrib_id(&req.plugin_id, &panel.id),
                ));
            }
        }
        if req.region.is_some() {
            let pid = "default".to_owned();
            return Some((pid.clone(), plugin_contrib_id(&req.plugin_id, &pid)));
        }
        None
    }

    fn ensure_panel_region_entry(
        &mut self,
        unique_id: &str,
        plugin_id: &str,
        panel_id: &str,
        clean: &mut ViewerPluginActionRequest,
    ) -> Option<String> {
        let region = clean.region.as_ref()?.clone();
        let reuse_id = clean
            .target_region_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .filter(|id| {
                self.state
                    .plugin_panels
                    .get(unique_id)
                    .is_some_and(|panel| panel.regions.iter().any(|e| e.region_id == *id))
            })
            .map(str::to_owned);
        let region_id = match reuse_id {
            Some(id) => id,
            None => {
                self.next_region_seq = self.next_region_seq.wrapping_add(1);
                format!("region-{}", self.next_region_seq)
            }
        };
        clean.target_region_id = Some(region_id.clone());

        let panel = self.ensure_panel_state_mut(unique_id, plugin_id, panel_id);
        if let Some(existing) = panel
            .regions
            .iter_mut()
            .find(|entry| entry.region_id == region_id)
        {
            existing.x = region.x;
            existing.y = region.y;
            existing.width = region.width;
            existing.height = region.height;
            existing.status = PluginJobStatus::Queued;
            existing.error_message = None;
        } else {
            panel.regions.push(PluginRegionEntry {
                region_id: region_id.clone(),
                x: region.x,
                y: region.y,
                width: region.width,
                height: region.height,
                visible: true,
                status: PluginJobStatus::Queued,
                error_message: None,
                result: None,
            });
        }
        panel.selected_region_id = Some(region_id.clone());
        Some(region_id)
    }

    fn sync_panel_region_outcome(
        &mut self,
        panel_unique_id: Option<&str>,
        region_id: Option<&str>,
        status: &PluginJobStatus,
        region_result: Option<&fw_protocol::plugin::RegionJobResult>,
        error_msg: Option<&str>,
    ) {
        let Some(puid) = panel_unique_id else {
            return;
        };
        let Some(panel) = self.state.plugin_panels.get_mut(puid) else {
            return;
        };
        if let Some(rid) = region_id
            && let Some(entry) = panel.regions.iter_mut().find(|e| e.region_id == rid)
        {
            entry.status = status.clone();
            entry.error_message = error_msg.map(str::to_owned);
            if let Some(res) = region_result {
                entry.result = Some(res.clone());
            }
        }
        if region_result.is_some()
            && let Some(rid) = region_id
        {
            panel.selected_region_id = Some(rid.to_owned());
        }
    }

    fn apply_plugin_action_result(
        &mut self,
        job_id: &str,
        plugin_id: &str,
        panel_id: Option<&str>,
        panel_unique_id: Option<&str>,
        region_id: Option<&str>,
        result: fw_protocol::plugin::PluginActionResult,
    ) {
        if !result.param_patches.is_empty() {
            let mut user_cfg = fw_shell::plugin::load_plugins_user_config(None);
            let mut merged = user_cfg.params_for(plugin_id);
            for (k, v) in &result.param_patches {
                merged.insert(k.clone(), v.clone());
            }
            user_cfg.set_params(plugin_id, merged.clone());
            let _ = fw_shell::plugin::save_plugins_user_config(&user_cfg, None);
            self.plugins.update_cached_user_params(plugin_id, merged);
            self.state.plugin_catalog = self.plugins.catalog().cloned();
        }

        if panel_unique_id.is_none() && !result.inspector_sections.is_empty() {
            self.state.plugin_inspector_sections = result.inspector_sections.clone();
        }

        let should_reload = result.reload_active_file;
        let auto_open_path = if result.auto_open_output {
            result.open_paths.first().cloned()
        } else {
            None
        };
        let target_puid = panel_unique_id.map(str::to_owned);
        if let Some(puid) = target_puid.as_deref() {
            let pid = panel_id.unwrap_or("default");
            let panel = self.ensure_panel_state_mut(puid, plugin_id, pid);
            if result.clear_regions {
                panel.regions.clear();
                panel.selected_region_id = None;
            }
            panel.active_job = Some(PluginJobStatus::Done);
            panel.notice = result.notice;
            panel.kv_sections = result.inspector_sections;
            panel.text_blocks = result.text_blocks;
            panel.open_paths = result
                .open_paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            panel.preview_image = result.preview_image;
        }

        if let Some(new_path) = auto_open_path.filter(|p| p.is_file()) {
            self.cancel_background_work();
            self.prefetch_slot = None;
            self.state.collection_epoch += 1;
            self.reset_reader_tracking();
            let epoch = self.state.collection_epoch;
            self.nav_step_dir = 1;

            let normalized_display = new_path.to_string_lossy().into_owned();
            let anchor_id = self.alloc_item_id();
            let anchor_entry = PlaylistEntry {
                id: anchor_id,
                path: new_path.clone(),
                display_path: normalized_display.clone(),
            };
            self.entries = vec![anchor_entry.clone()];
            self.sync_playlist_projection();
            self.state.current_index = Some(0);
            self.state.fit_to_window = true;
            self.state.zoom = 1.0;
            self.state.pan_x = 0.0;
            self.state.pan_y = 0.0;
            self.state.rotation_deg = 0;
            self.state.flip_h = false;
            self.state.flip_v = false;

            if let Some(parent) = new_path.parent() {
                let parent_dir = if parent.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    parent.to_path_buf()
                };
                if parent_dir.is_dir() {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.active_scan_cancel = Some(cancel.clone());
                    self.state.scan_in_progress = true;
                    self.pending_scan = Some(PendingScanJob {
                        collection_epoch: epoch,
                        anchor_item_id: anchor_id,
                        anchor_path: new_path,
                        anchor_display: normalized_display,
                        parent_dir,
                        cancel,
                    });
                }
            }
            self.schedule_decode(&anchor_entry);
        } else if should_reload
            && let Some(idx) = self.state.current_index
            && let Some(entry) = self.entries.get(idx).cloned()
        {
            if let Some((_, ref cached_path, _)) = self.prefetch_slot
                && cached_path == &entry.path
            {
                self.prefetch_slot = None;
            }
            self.schedule_decode(&entry);
        }

        if let Some(ref reg_res) = result.region_result {
            self.sync_panel_region_outcome(
                target_puid.as_deref(),
                region_id,
                &PluginJobStatus::Done,
                Some(reg_res),
                None,
            );
            if let Some(puid) = target_puid {
                self.state.region_tool = RegionToolState::ShowingResult {
                    panel_unique_id: puid,
                    job_id: job_id.to_owned(),
                };
            }
        } else if region_id.is_some() {
            self.sync_panel_region_outcome(
                target_puid.as_deref(),
                region_id,
                &PluginJobStatus::Done,
                None,
                None,
            );
        }
    }

    fn decode_budget(&self) -> DecodeBudget {
        let gl_max = self
            .gpu_max_texture_side
            .as_ref()
            .map(|a| a.load(Ordering::Relaxed))
            .filter(|&v| v > 0)
            .unwrap_or(self.config.cache.gpu_single_tex_max_edge);
        let single_edge = gl_max.min(self.config.cache.gpu_single_tex_max_edge);
        DecodeBudget {
            limits: self.limits,
            ram_budget_bytes: u64::from(self.config.decode.ram_budget_mib) * 1024 * 1024,
            single_tex_max_edge: single_edge,
            single_tex_max_bytes: 64 * 1024 * 1024,
            overview_max_edge: 2048,
        }
    }

    fn apply_decode_outcome(
        &mut self,
        job_id: u64,
        item_id: u64,
        display_path: String,
        elapsed_ms: f64,
        result: Result<DecodedImage, ImageCodecError>,
    ) -> Option<ViewerEvent> {
        let current_job = self.latest_job_id.load(Ordering::SeqCst);
        if job_id != current_job || self.state.active_item_id != Some(item_id) {
            self.stale_drops += 1;
            return None;
        }

        self.state.revision += 1;
        self.state.content_generation += 1;
        let rev = self.state.revision;
        let generation = self.state.content_generation;
        // New pixels supersede any plugin overlay/job from the previous image.
        self.clear_plugin_state();
        // A different image must not inherit the previous Quick Edit stack.
        let size = self.state.image_info.as_ref().map(|i| [i.width, i.height]);
        self.state.edit = edit::reset_edit_state(size);

        match result {
            Ok(decoded) => {
                let width = decoded.width;
                let height = decoded.height;
                self.reader_hub.record_dimension(
                    self.state.collection_epoch,
                    item_id,
                    [width, height],
                );
                self.state.load_status = LoadStatus::Ready;
                self.state.image_info = Some(ImageSummary {
                    width,
                    height,
                    format: decoded.format.as_str().to_owned(),
                    file_bytes: decoded.file_bytes,
                    orientation: decoded.orientation,
                });
                self.state.last_error = None;
                self.frames.publish(Some(ActiveDecodedFrame {
                    content_generation: generation,
                    revision: rev,
                    item_id: Some(item_id),
                    path: display_path.clone(),
                    decode_ms: elapsed_ms,
                    image: decoded,
                }));
                if let Some(hook) = &self.on_content_settled {
                    hook(generation, None);
                }
                self.schedule_neighbor_prefetch_if_eligible();
                Some(ViewerEvent::ContentReady {
                    revision: rev,
                    content_generation: generation,
                    path: display_path,
                    width,
                    height,
                })
            }
            Err(err) => {
                let proto_err = ProtocolError::new(err.code(), err.to_string());
                self.state.load_status = LoadStatus::Error;
                self.state.image_info = None;
                self.state.last_error = Some(proto_err.clone());
                self.frames.publish(None);
                if let Some(hook) = &self.on_content_settled {
                    hook(generation, Some(&proto_err));
                }
                Some(ViewerEvent::ContentFailed {
                    revision: rev,
                    content_generation: generation,
                    path: display_path,
                    error: proto_err,
                })
            }
        }
    }

    fn apply_directory_scan(
        &mut self,
        collection_epoch: u64,
        anchor_item_id: u64,
        anchor_path: PathBuf,
        anchor_display: String,
        result: Result<Vec<ScannedFile>, String>,
    ) -> Option<ViewerEvent> {
        if collection_epoch != self.state.collection_epoch {
            return None;
        }
        self.state.scan_in_progress = false;

        let Ok(mut scanned) = result else {
            self.state.revision += 1;
            return Some(ViewerEvent::DirectoryScanUpdated {
                revision: self.state.revision,
                collection_epoch,
                total_items: self.entries.len(),
                scan_in_progress: false,
            });
        };

        // Match the explicitly opened anchor inside `scanned` without calling `stat()` or
        // `canonicalize()` on sibling entries: exact path match first, then filename match
        // inside the same scanned parent directory.
        let anchor_file_name = anchor_path.file_name();
        let mut matched_anchor_idx: Option<usize> =
            scanned.iter().position(|sf| sf.path == anchor_path);
        if matched_anchor_idx.is_none()
            && let Some(afn) = anchor_file_name
        {
            matched_anchor_idx = scanned
                .iter()
                .position(|sf| sf.path.file_name() == Some(afn));
        }

        if matched_anchor_idx.is_none() {
            let anchor_name = anchor_file_name
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| anchor_display.clone());
            scanned.push(ScannedFile {
                path: anchor_path.clone(),
                display_name: anchor_name,
            });
            scanned.sort_unstable_by(compare_natural_paths);
            matched_anchor_idx = scanned.iter().position(|sf| sf.path == anchor_path);
        }

        let mut merged = Vec::with_capacity(scanned.len());
        for (idx, sf) in scanned.into_iter().enumerate() {
            let is_anchor = matched_anchor_idx == Some(idx);
            let id = if is_anchor {
                anchor_item_id
            } else {
                self.alloc_item_id()
            };
            let display_path = if is_anchor {
                anchor_display.clone()
            } else {
                sf.path.to_string_lossy().into_owned()
            };
            merged.push(PlaylistEntry {
                id,
                path: sf.path,
                display_path,
            });
        }

        let active_id = self.state.active_item_id.unwrap_or(anchor_item_id);
        let new_idx = merged.iter().position(|e| e.id == active_id).unwrap_or(0);
        self.entries = merged;
        self.sync_playlist_projection();
        self.state.current_index = Some(new_idx);
        self.state.revision += 1;
        self.schedule_neighbor_prefetch_if_eligible();

        Some(ViewerEvent::DirectoryScanUpdated {
            revision: self.state.revision,
            collection_epoch,
            total_items: self.entries.len(),
            scan_in_progress: false,
        })
    }

    /// Synchronous deterministic execution path used strictly for isolated sandbox journal replay.
    pub fn apply_sync_for_replay(&mut self, envelope: Envelope<ViewerCommand>) -> CommandResponse {
        let resp = self.dispatch(envelope);
        if let Some(job) = self.pending_decode.take() {
            let budget = self.decode_budget();
            let decoded =
                decode_image_with_budget(&job.path, &budget, self.config.decode.auto_orient_exif);
            let _ =
                self.apply_decode_outcome(job.job_id, job.item_id, job.display_path, 0.0, decoded);
        }
        if let Some(scan_job) = self.pending_scan.take() {
            let scanned = self
                .scanner
                .scan_siblings(&scan_job.parent_dir, &scan_job.cancel)
                .map_err(|e| e.to_string());
            let _ = self.apply_directory_scan(
                scan_job.collection_epoch,
                scan_job.anchor_item_id,
                scan_job.anchor_path,
                scan_job.anchor_display,
                scanned,
            );
        }
        self.pending_prefetch_target = None;
        resp
    }
}

impl AppCore for ViewerCore {
    type State = ViewerState;
    type Command = ViewerCommand;
    type Query = ViewerQuery;
    type Event = ViewerEvent;
    type Custom = ViewerCustomMsg;

    fn snapshot(&self) -> Self::State {
        self.state.clone()
    }

    fn revision(&self) -> u64 {
        self.state.revision
    }

    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
        match envelope.command {
            ViewerCommand::OpenFiles { paths } => {
                let decoded_inputs: Vec<PathBuf> = paths
                    .into_iter()
                    .filter_map(|p| decode_uri_or_path(&p))
                    .collect();
                if decoded_inputs.is_empty() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "paths list cannot be empty"),
                    );
                }

                // Expand any directories or container archives (`.cbz`, `.zip`, `.pdf`) included
                // in `OpenFiles` while keeping explicit image file entries untouched (`0` eager `stat`).
                let no_cancel = AtomicBool::new(false);
                let mut resolved_files: Vec<PathBuf> = Vec::with_capacity(decoded_inputs.len());
                for p in &decoded_inputs {
                    if p.is_dir() {
                        if let ResolvedOpenPlan::ExplicitFiles(folder_imgs) =
                            resolve_open_paths(std::slice::from_ref(p), &no_cancel)
                        {
                            resolved_files.extend(folder_imgs);
                        }
                    } else if is_supported_container_path(p).is_some() {
                        if let Ok(entries) = enumerate_container_entries(p) {
                            resolved_files
                                .extend(entries.into_iter().map(|vr| vr.to_virtual_path()));
                        }
                    } else {
                        resolved_files.push(p.clone());
                    }
                }

                if resolved_files.is_empty() {
                    let err = ProtocolError::new(
                        "empty_folder",
                        format!(
                            "no supported images found in {}",
                            decoded_inputs[0].display()
                        ),
                    );
                    self.cancel_background_work();
                    self.prefetch_slot = None;
                    self.state.collection_epoch += 1;
                    self.reset_reader_tracking();
                    self.entries.clear();
                    self.sync_playlist_projection();
                    self.state.current_index = None;
                    self.state.active_item_id = None;
                    self.state.current_path = None;
                    self.state.load_status = LoadStatus::Error;
                    self.state.image_info = None;
                    self.state.last_error = Some(err.clone());
                    self.frames.publish(None);
                    self.state.revision += 1;
                    return CommandResponse::failed(envelope.id, self.state.revision, err);
                }

                // Explicit multi-file list: cancel any folder scan and do NOT enumerate parents.
                self.cancel_background_work();
                self.prefetch_slot = None;
                self.state.collection_epoch += 1;
                self.reset_reader_tracking();
                self.nav_step_dir = 1;

                self.entries = resolved_files
                    .into_iter()
                    .map(|pb| {
                        let id = self.alloc_item_id();
                        let display_path = pb.to_string_lossy().into_owned();
                        PlaylistEntry {
                            id,
                            path: pb,
                            display_path,
                        }
                    })
                    .collect();
                self.sync_playlist_projection();
                self.state.current_index = Some(0);
                self.state.fit_to_window = true;
                self.state.zoom = 1.0;
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                self.state.revision += 1;
                let first = self.entries[0].clone();
                let job_id = self.schedule_decode(&first);
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("decode-{job_id}"),
                )
            }
            ViewerCommand::Open { path } => {
                let Some(pb) = decode_uri_or_path(&path) else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "path cannot be empty"),
                    );
                };

                // Directory open support (`Open Folder` / drag-drop folder / CLI directory):
                if pb.is_dir() {
                    let no_cancel = AtomicBool::new(false);
                    return match resolve_open_paths(std::slice::from_ref(&pb), &no_cancel) {
                        ResolvedOpenPlan::ExplicitFiles(folder_files) => {
                            self.cancel_background_work();
                            self.prefetch_slot = None;
                            self.state.collection_epoch += 1;
                            self.reset_reader_tracking();
                            self.nav_step_dir = 1;
                            self.entries = folder_files
                                .into_iter()
                                .map(|fp| {
                                    let id = self.alloc_item_id();
                                    let display_path = fp.to_string_lossy().into_owned();
                                    PlaylistEntry {
                                        id,
                                        path: fp,
                                        display_path,
                                    }
                                })
                                .collect();
                            self.sync_playlist_projection();
                            self.state.current_index = Some(0);
                            self.state.fit_to_window = true;
                            self.state.zoom = 1.0;
                            self.state.pan_x = 0.0;
                            self.state.pan_y = 0.0;
                            self.state.revision += 1;
                            let first = self.entries[0].clone();
                            let job_id = self.schedule_decode(&first);
                            CommandResponse::accepted(
                                envelope.id,
                                self.state.revision,
                                format!("decode-{job_id}"),
                            )
                        }
                        _ => {
                            let err = ProtocolError::new(
                                "empty_folder",
                                format!("no supported images found in folder: {}", pb.display()),
                            );
                            self.cancel_background_work();
                            self.prefetch_slot = None;
                            self.state.collection_epoch += 1;
                            self.entries.clear();
                            self.sync_playlist_projection();
                            self.state.current_index = None;
                            self.state.active_item_id = None;
                            self.state.current_path = None;
                            self.state.load_status = LoadStatus::Error;
                            self.state.image_info = None;
                            self.state.last_error = Some(err.clone());
                            self.frames.publish(None);
                            self.state.revision += 1;
                            CommandResponse::failed(envelope.id, self.state.revision, err)
                        }
                    };
                }

                // Container archive / multi-page document support (`.cbz`, `.zip`, `.pdf`),
                // including direct re-open/refresh of a `photon-zip://` or `photon-pdf://` locator.
                let virtual_target = VirtualEntryRef::parse(&pb);
                let container_target = virtual_target
                    .as_ref()
                    .map(|vr| vr.container_path().to_path_buf())
                    .or_else(|| is_supported_container_path(&pb).map(|_| pb.clone()));
                if let Some(container_path) = container_target {
                    self.cancel_background_work();
                    self.prefetch_slot = None;
                    self.state.collection_epoch += 1;
                    self.reset_reader_tracking();
                    self.nav_step_dir = 1;
                    return match enumerate_container_entries(&container_path) {
                        Ok(entries) if !entries.is_empty() => {
                            self.entries = entries
                                .into_iter()
                                .map(|vr| {
                                    let id = self.alloc_item_id();
                                    let display_path = vr.to_virtual_string();
                                    let path = PathBuf::from(&display_path);
                                    PlaylistEntry {
                                        id,
                                        path,
                                        display_path,
                                    }
                                })
                                .collect();
                            self.sync_playlist_projection();
                            let start_idx = virtual_target
                                .as_ref()
                                .and_then(|_| self.entries.iter().position(|e| e.path == pb))
                                .unwrap_or(0);
                            self.state.current_index = Some(start_idx);
                            self.state.fit_to_window = true;
                            self.state.zoom = 1.0;
                            self.state.pan_x = 0.0;
                            self.state.pan_y = 0.0;
                            self.state.rotation_deg = 0;
                            self.state.flip_h = false;
                            self.state.flip_v = false;
                            self.state.revision += 1;
                            let entry = self.entries[start_idx].clone();
                            let job_id = self.schedule_decode(&entry);
                            CommandResponse::accepted(
                                envelope.id,
                                self.state.revision,
                                format!("decode-{job_id}"),
                            )
                        }
                        Ok(_) => {
                            let err = ProtocolError::new(
                                ERR_UNSUPPORTED,
                                format!(
                                    "no readable pages or images inside {}",
                                    container_path.display()
                                ),
                            );
                            self.entries.clear();
                            self.sync_playlist_projection();
                            self.state.current_index = None;
                            self.state.active_item_id = None;
                            self.state.current_path =
                                Some(container_path.to_string_lossy().into_owned());
                            self.state.load_status = LoadStatus::Error;
                            self.state.image_info = None;
                            self.state.last_error = Some(err.clone());
                            self.frames.publish(None);
                            self.state.revision += 1;
                            CommandResponse::failed(envelope.id, self.state.revision, err)
                        }
                        Err(e) => {
                            let err = ProtocolError::new(ERR_UNSUPPORTED, e.to_string());
                            self.entries.clear();
                            self.sync_playlist_projection();
                            self.state.current_index = None;
                            self.state.active_item_id = None;
                            self.state.current_path =
                                Some(container_path.to_string_lossy().into_owned());
                            self.state.load_status = LoadStatus::Error;
                            self.state.image_info = None;
                            self.state.last_error = Some(err.clone());
                            self.frames.publish(None);
                            self.state.revision += 1;
                            CommandResponse::failed(envelope.id, self.state.revision, err)
                        }
                    };
                }

                // Zero-wait single-file critical path:
                // 1. Immediately decode the requested file as item 0 with a stable ItemId.
                // 2. Enumerate sibling images in its parent folder asynchronously in the background.
                self.cancel_background_work();
                self.prefetch_slot = None;
                self.state.collection_epoch += 1;
                self.reset_reader_tracking();
                let epoch = self.state.collection_epoch;
                self.nav_step_dir = 1;

                let normalized_display = pb.to_string_lossy().into_owned();
                let anchor_id = self.alloc_item_id();
                let anchor_entry = PlaylistEntry {
                    id: anchor_id,
                    path: pb.clone(),
                    display_path: normalized_display.clone(),
                };
                self.entries = vec![anchor_entry.clone()];
                self.sync_playlist_projection();
                self.state.current_index = Some(0);
                self.state.fit_to_window = true;
                self.state.zoom = 1.0;
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;

                if let Some(parent) = pb.parent() {
                    let parent_dir = if parent.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        parent.to_path_buf()
                    };
                    if parent_dir.is_dir() {
                        let cancel = Arc::new(AtomicBool::new(false));
                        self.active_scan_cancel = Some(cancel.clone());
                        self.state.scan_in_progress = true;
                        self.pending_scan = Some(PendingScanJob {
                            collection_epoch: epoch,
                            anchor_item_id: anchor_id,
                            anchor_path: pb,
                            anchor_display: normalized_display,
                            parent_dir,
                            cancel,
                        });
                    }
                }

                self.state.revision += 1;
                let job_id = self.schedule_decode(&anchor_entry);
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("decode-{job_id}"),
                )
            }
            ViewerCommand::SelectIndex { index } => {
                let Some(entry) = self.entries.get(index).cloned() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!(
                                "index {index} out of bounds (playlist length {})",
                                self.entries.len()
                            ),
                        ),
                    );
                };
                if let Some(prev) = self.state.current_index {
                    self.nav_step_dir = if index >= prev { 1 } else { -1 };
                }
                self.cancel_prefetch();
                self.state.current_index = Some(index);
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                self.state.revision += 1;
                let job_id = self.schedule_decode(&entry);
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("decode-{job_id}"),
                )
            }
            ViewerCommand::Next => {
                if self.entries.is_empty() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "playlist is empty"),
                    );
                }
                let len = self.entries.len();
                let next_idx = if self.state.view_mode == ViewerViewMode::Dual {
                    let dims = self.entry_dimensions();
                    step_dual_spread_index(
                        len,
                        &dims,
                        self.state.current_index,
                        self.state.manga_cover_separate,
                        1,
                    )
                    .unwrap_or_else(|| self.state.current_index.map(|i| (i + 1) % len).unwrap_or(0))
                } else {
                    self.state.current_index.map(|i| (i + 1) % len).unwrap_or(0)
                };
                let entry = self.entries[next_idx].clone();
                self.nav_step_dir = 1;
                self.cancel_prefetch();
                self.state.current_index = Some(next_idx);
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                self.state.revision += 1;
                let job_id = self.schedule_decode(&entry);
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("decode-{job_id}"),
                )
            }
            ViewerCommand::Previous => {
                if self.entries.is_empty() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "playlist is empty"),
                    );
                }
                let len = self.entries.len();
                let prev_idx = if self.state.view_mode == ViewerViewMode::Dual {
                    let dims = self.entry_dimensions();
                    step_dual_spread_index(
                        len,
                        &dims,
                        self.state.current_index,
                        self.state.manga_cover_separate,
                        -1,
                    )
                    .unwrap_or_else(|| {
                        self.state
                            .current_index
                            .map(|i| if i == 0 { len - 1 } else { i - 1 })
                            .unwrap_or(0)
                    })
                } else {
                    self.state
                        .current_index
                        .map(|i| if i == 0 { len - 1 } else { i - 1 })
                        .unwrap_or(0)
                };
                let entry = self.entries[prev_idx].clone();
                self.nav_step_dir = -1;
                self.cancel_prefetch();
                self.state.current_index = Some(prev_idx);
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                self.state.revision += 1;
                let job_id = self.schedule_decode(&entry);
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("decode-{job_id}"),
                )
            }
            ViewerCommand::SetZoom { zoom } => {
                if !zoom.is_finite() || zoom <= 0.0 {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("zoom must be finite and > 0.0 (got {zoom})"),
                        ),
                    );
                }
                self.state.fit_to_window = false;
                let (min_z, max_z) = if self.state.view_mode == ViewerViewMode::Vertical {
                    (MIN_MANHWA_ZOOM, MAX_MANHWA_ZOOM)
                } else {
                    (MIN_ZOOM, MAX_ZOOM)
                };
                self.state.zoom = zoom.clamp(min_z, max_z);
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::ZoomBy { factor } => {
                if !factor.is_finite() || factor <= 0.0 {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("zoom factor must be finite and > 0.0 (got {factor})"),
                        ),
                    );
                }
                self.state.fit_to_window = false;
                let (min_z, max_z) = if self.state.view_mode == ViewerViewMode::Vertical {
                    (MIN_MANHWA_ZOOM, MAX_MANHWA_ZOOM)
                } else {
                    (MIN_ZOOM, MAX_ZOOM)
                };
                self.state.zoom = (self.state.zoom * factor).clamp(min_z, max_z);
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::PanBy { dx, dy } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "pan offsets must be finite"),
                    );
                }
                self.state.pan_x += dx;
                self.state.pan_y += dy;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::SetActualSize => {
                self.state.fit_to_window = false;
                self.state.zoom = 1.0;
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::ResetView => {
                self.state.fit_to_window = true;
                self.state.zoom = 1.0;
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::RotateLeft => {
                self.state.rotation_deg = (self.state.rotation_deg - 90).rem_euclid(360);
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::RotateRight => {
                self.state.rotation_deg = (self.state.rotation_deg + 90).rem_euclid(360);
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::ResetRotation => {
                self.state.rotation_deg = 0;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::FlipHorizontal => {
                self.state.flip_h = !self.state.flip_h;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::FlipVertical => {
                self.state.flip_v = !self.state.flip_v;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::RemoveCurrentItem => {
                let Some(idx) = self.state.current_index else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "no active item to remove"),
                    );
                };
                if idx < self.entries.len() {
                    self.entries.remove(idx);
                }
                self.cancel_prefetch();
                self.sync_playlist_projection();
                self.state.pan_x = 0.0;
                self.state.pan_y = 0.0;
                self.state.rotation_deg = 0;
                self.state.flip_h = false;
                self.state.flip_v = false;
                if self.entries.is_empty() {
                    self.state.current_index = None;
                    self.state.active_item_id = None;
                    self.state.current_path = None;
                    self.state.load_status = LoadStatus::Idle;
                    self.state.image_info = None;
                    self.state.last_error = None;
                    self.frames.publish(None);
                    self.state.revision += 1;
                    CommandResponse::completed(envelope.id, self.state.revision)
                } else {
                    let next_idx = idx.min(self.entries.len() - 1);
                    let entry = self.entries[next_idx].clone();
                    self.state.current_index = Some(next_idx);
                    self.state.revision += 1;
                    let job_id = self.schedule_decode(&entry);
                    CommandResponse::accepted(
                        envelope.id,
                        self.state.revision,
                        format!("decode-{job_id}"),
                    )
                }
            }
            ViewerCommand::SyncActiveIndex { index } => {
                let Some(entry) = self.entries.get(index) else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!(
                                "index {index} out of bounds (playlist length {})",
                                self.entries.len()
                            ),
                        ),
                    );
                };
                if self.state.current_index != Some(index) {
                    self.state.current_index = Some(index);
                    self.state.active_item_id = Some(entry.id);
                    self.state.current_path = Some(entry.display_path.clone());
                    if let Some(frame) = self
                        .reader_hub
                        .get_frame(self.state.collection_epoch, entry.id)
                    {
                        self.state.image_info = Some(ImageSummary {
                            width: frame.image.width,
                            height: frame.image.height,
                            format: frame.image.format.as_str().to_owned(),
                            file_bytes: frame.image.file_bytes,
                            orientation: frame.image.orientation,
                        });
                    }
                    self.state.revision += 1;
                }
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::SetViewMode { mode } => {
                let left_strip = self.state.view_mode == ViewerViewMode::Vertical
                    && mode != ViewerViewMode::Vertical;
                if self.state.view_mode != mode {
                    self.state.view_mode = mode;
                    self.state.fit_to_window = true;
                    self.state.zoom = 1.0;
                    self.state.pan_x = 0.0;
                    self.state.pan_y = 0.0;
                    self.state.revision += 1;
                }
                // Manhwa scrolling updates `current_index` via `SyncActiveIndex` without decoding,
                // so the single/dual canvas would otherwise keep painting the page that was visible
                // before entering the strip. Re-anchor the frame to the active page on exit.
                if left_strip
                    && let Some(index) = self.state.current_index
                    && let Some(entry) = self.entries.get(index).cloned()
                    && self
                        .frames
                        .latest()
                        .and_then(|f| f.item_id)
                        .is_none_or(|id| id != entry.id)
                {
                    let job_id = self.schedule_decode(&entry);
                    self.state.revision += 1;
                    return CommandResponse::accepted(
                        envelope.id,
                        self.state.revision,
                        format!("decode-{job_id}"),
                    );
                }
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::SetReaderOptions {
                manga_rtl,
                manga_cover_separate,
                manga_page_gap_pt,
                manhwa_fit_mode,
            } => {
                if let Some(v) = manga_rtl {
                    self.state.manga_rtl = v;
                }
                if let Some(v) = manga_cover_separate {
                    self.state.manga_cover_separate = v;
                }
                if let Some(v) = manga_page_gap_pt {
                    self.state.manga_page_gap_pt = v.clamp(0, 64);
                }
                if let Some(v) = manhwa_fit_mode {
                    self.state.manhwa_fit_mode = v;
                }
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::SetIoMode { mode } => {
                self.config.io.mode = mode;
                self.io_gate.set_mode(mode);
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::PluginList { refresh } => {
                // Lazy discovery: the registry stays `None` until this command is dispatched.
                let profile = if cfg!(debug_assertions) {
                    Some("dev")
                } else {
                    None
                };
                self.plugins.reap_idle_workers();
                self.plugins.ensure_discovered(refresh, profile);
                self.state.plugin_catalog = self.plugins.catalog().cloned();
                self.state.revision += 1;
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("plugins-{}", self.plugins.discovered_count()),
                )
            }
            ViewerCommand::PluginWarmup {
                plugin_id,
                panel_id,
            } => {
                let profile = if cfg!(debug_assertions) {
                    Some("dev")
                } else {
                    None
                };
                self.plugins.reap_idle_workers();
                match self.plugins.warmup_plugin(&plugin_id, panel_id, profile) {
                    Ok(job_id) => CommandResponse::accepted(
                        envelope.id,
                        self.state.revision,
                        if job_id.is_empty() {
                            "warmup-skipped".to_owned()
                        } else {
                            job_id
                        },
                    ),
                    Err(err) => CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new("plugin_warmup_failed", err),
                    ),
                }
            }
            ViewerCommand::SetPluginPanelTool {
                panel_unique_id,
                pointer_mode,
            } => {
                if let Some((plugin_id, panel_id)) = Self::split_panel_unique_id(&panel_unique_id) {
                    let panel =
                        self.ensure_panel_state_mut(&panel_unique_id, &plugin_id, &panel_id);
                    panel.pointer_mode = pointer_mode;
                } else if let Some(panel) = self.state.plugin_panels.get_mut(&panel_unique_id) {
                    panel.pointer_mode = pointer_mode;
                }
                let mut region_tool = std::mem::take(&mut self.state.region_tool);
                if pointer_mode {
                    self.pending_plugin_job = None;
                    self.plugins.set_panel_tool(None, &mut region_tool);
                    if self.state.active_region_panel_id.as_deref()
                        == Some(panel_unique_id.as_str())
                    {
                        self.state.active_region_panel_id = None;
                    }
                    self.state.active_plugin_job = None;
                } else {
                    self.state.active_region_panel_id = Some(panel_unique_id.clone());
                    self.plugins
                        .set_panel_tool(Some(panel_unique_id.clone()), &mut region_tool);
                }
                self.state.region_tool = region_tool;
                self.state.revision += 1;
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    if pointer_mode {
                        "plugin-panel-pointer"
                    } else {
                        "plugin-panel-armed"
                    },
                )
            }
            ViewerCommand::InvokePluginAction { request } => {
                let profile = if cfg!(debug_assertions) {
                    Some("dev")
                } else {
                    None
                };
                self.plugins.ensure_discovered(false, profile);
                self.state.plugin_catalog = self.plugins.catalog().cloned();

                let mut clean = request.sanitized();
                if clean.plugin_id.is_empty() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "plugin_id must not be empty"),
                    );
                }
                if clean.region.as_ref().is_some_and(|r| r.is_degenerate()) {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "region selection is empty"),
                    );
                }
                let Some(document_id) = self.state.current_path.clone() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_NOT_READY, "no image is open"),
                    );
                };
                let ready = self
                    .frames
                    .latest()
                    .is_some_and(|f| f.content_generation == self.state.content_generation);
                if !ready {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_NOT_READY, "image content is not ready"),
                    );
                }

                let panel_ids = self.resolve_panel_ids_for_request(&clean);
                if let Some((ref pid, ref puid)) = panel_ids {
                    if clean.panel_id.is_none() {
                        clean.panel_id = Some(pid.clone());
                    }
                    if !clean.preview && clean.region.is_some() {
                        let plugin_id = clean.plugin_id.clone();
                        let _ = self.ensure_panel_region_entry(puid, &plugin_id, pid, &mut clean);
                    } else {
                        let panel = self.ensure_panel_state_mut(puid, &clean.plugin_id, pid);
                        panel.active_job = Some(PluginJobStatus::Queued);
                    }
                    self.state.active_region_panel_id = Some(puid.clone());
                }

                let title = std::path::Path::new(&document_id)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned);
                let img_info = self.state.image_info.clone();
                let virtual_entry = self.current_entry_is_virtual();
                let source_file_path = self.current_source_file_path();
                let materials = viewer_protocol::plugin::PluginActionMaterials {
                    request: clean.clone(),
                    document_id,
                    title,
                    format: img_info.as_ref().map(|i| i.format.clone()),
                    width: img_info.as_ref().map(|i| i.width),
                    height: img_info.as_ref().map(|i| i.height),
                    page_index: self.state.current_index.unwrap_or(0),
                    page_count: self.entries.len(),
                    orientation_applied: true,
                    virtual_entry,
                };
                let content_generation = self.state.content_generation;
                let hook = clean.hook.clone().unwrap_or_else(|| {
                    if clean.region.is_some() {
                        fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION.to_owned()
                    } else {
                        fw_protocol::plugin::HOOK_IMAGE_ACTION.to_owned()
                    }
                });
                let entry = viewer_protocol::plugin::PluginActionJournalEntry::from_request(
                    &materials.request,
                    &hook,
                    &materials.document_id,
                    materials.page_index,
                    content_generation,
                    materials.virtual_entry,
                );
                let checksum = entry.checksum();
                self.pending_plugin_job = Some(PendingPluginJob {
                    request: clean.clone(),
                    materials,
                    source_file_path,
                    content_generation,
                });
                self.state.active_plugin_job = Some(PluginJobStatus::Queued);
                if clean.region.is_some()
                    && let Some((_, ref puid)) = panel_ids
                {
                    self.state.region_tool = RegionToolState::Pending {
                        panel_unique_id: puid.clone(),
                        job_id: "pending".to_owned(),
                    };
                }
                self.state.revision += 1;
                let mut resp = CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    format!("plugin-action-queued:{checksum}"),
                );
                resp.data = Some(serde_json::json!({
                    "journal": entry,
                    "checksum": checksum,
                }));
                resp
            }
            ViewerCommand::CancelPluginJob { job_id, plugin_id } => {
                let mut cancelled = false;
                let matches_pending = self.pending_plugin_job.as_ref().is_some_and(|pending| {
                    plugin_id
                        .as_deref()
                        .is_none_or(|pid| pending.request.plugin_id == pid)
                });
                if matches_pending {
                    self.pending_plugin_job = None;
                    cancelled = true;
                }
                let matches_active = plugin_id.as_deref().is_none_or(|pid| {
                    self.plugins
                        .active_job_info()
                        .is_some_and(|(active_pid, _)| active_pid == pid)
                });
                if matches_active && self.plugins.cancel(job_id.as_deref()) {
                    cancelled = true;
                }
                if cancelled || self.state.active_plugin_job.is_some() {
                    self.state.active_plugin_job = Some(PluginJobStatus::Cancelled);
                    if let Some(puid) = self.state.active_region_panel_id.clone()
                        && let Some(panel) = self.state.plugin_panels.get_mut(&puid)
                    {
                        panel.active_job = Some(PluginJobStatus::Cancelled);
                        if let Some(sel) = panel.selected_region_id.clone() {
                            self.sync_panel_region_outcome(
                                Some(&puid),
                                Some(&sel),
                                &PluginJobStatus::Cancelled,
                                None,
                                None,
                            );
                        }
                    }
                    if matches!(self.state.region_tool, RegionToolState::Pending { .. }) {
                        self.state.region_tool = RegionToolState::Inactive;
                    }
                }
                self.state.revision += 1;
                CommandResponse::accepted(
                    envelope.id,
                    self.state.revision,
                    if cancelled {
                        "plugin-job-cancelled"
                    } else {
                        "plugin-job-idle"
                    },
                )
            }
            ViewerCommand::SetPluginParams {
                plugin_id,
                params,
                cancel_active,
            } => {
                let profile = if cfg!(debug_assertions) {
                    Some("dev")
                } else {
                    None
                };
                self.plugins.ensure_discovered(false, profile);

                let mut user_cfg = fw_shell::plugin::load_plugins_user_config(None);
                let previous = self
                    .plugins
                    .catalog()
                    .and_then(|c| c.find(&plugin_id))
                    .map(|p| p.effective_params())
                    .unwrap_or_else(|| user_cfg.params_for(&plugin_id));
                let mut merged = user_cfg.params_for(&plugin_id);
                for (k, v) in &params {
                    merged.insert(k.clone(), v.clone());
                }
                user_cfg.set_params(&plugin_id, merged.clone());
                let _ = fw_shell::plugin::save_plugins_user_config(&user_cfg, None);

                let has_invalidating_change = self
                    .plugins
                    .catalog()
                    .and_then(|c| c.find(&plugin_id))
                    .is_some_and(|summary| {
                        summary.params.iter().any(|spec| {
                            spec.invalidates_active_job
                                && params.get(&spec.key).is_some_and(|next_val| {
                                    previous.get(&spec.key) != Some(next_val)
                                })
                        })
                    });

                self.plugins.update_cached_user_params(&plugin_id, merged);
                self.state.plugin_catalog = self.plugins.catalog().cloned();

                let mut cancelled = false;
                if cancel_active || has_invalidating_change {
                    let pending_for_plugin = self
                        .pending_plugin_job
                        .as_ref()
                        .is_some_and(|p| p.request.plugin_id == plugin_id);
                    let active_for_plugin = self
                        .plugins
                        .active_job_info()
                        .is_some_and(|(active_pid, _)| active_pid == plugin_id);
                    let state_active_for_plugin = self.state.plugin_panels.values().any(|panel| {
                        panel.plugin_id == plugin_id
                            && matches!(
                                panel.active_job,
                                Some(PluginJobStatus::Queued | PluginJobStatus::Running { .. })
                            )
                    });
                    if pending_for_plugin || active_for_plugin || state_active_for_plugin {
                        self.pending_plugin_job = None;
                        self.plugins.cancel(None);
                        self.state.active_plugin_job = Some(PluginJobStatus::Cancelled);
                        for panel in self.state.plugin_panels.values_mut() {
                            if panel.plugin_id == plugin_id {
                                panel.active_job = Some(PluginJobStatus::Cancelled);
                            }
                        }
                        self.state.region_tool = RegionToolState::Inactive;
                        cancelled = true;
                    }
                }
                self.state.revision += 1;
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.message = Some(
                    if cancelled {
                        "plugin-params-applied-job-cancelled"
                    } else {
                        "plugin-params-applied"
                    }
                    .to_owned(),
                );
                resp
            }
            ViewerCommand::ClearPluginPanelResults { panel_unique_id } => {
                if self.state.active_region_panel_id.as_deref() == Some(panel_unique_id.as_str()) {
                    self.pending_plugin_job = None;
                    self.plugins.cancel(None);
                    self.state.active_plugin_job = None;
                }
                if let Some(panel) = self.state.plugin_panels.get_mut(&panel_unique_id) {
                    panel.active_job = None;
                    panel.notice = None;
                    panel.kv_sections.clear();
                    panel.text_blocks.clear();
                    panel.open_paths.clear();
                    panel.preview_image = None;
                    panel.regions.clear();
                    panel.selected_region_id = None;
                }
                if self.state.region_tool.panel_unique_id() == Some(panel_unique_id.as_str()) {
                    self.state.region_tool = RegionToolState::Inactive;
                }
                self.state.revision += 1;
                CommandResponse::accepted(envelope.id, self.state.revision, "plugin-panel-cleared")
            }
            ViewerCommand::SelectPluginRegion {
                panel_unique_id,
                region_id,
            } => {
                if let Some(panel) = self.state.plugin_panels.get_mut(&panel_unique_id)
                    && panel.regions.iter().any(|e| e.region_id == region_id)
                {
                    panel.selected_region_id = Some(region_id);
                    self.state.revision += 1;
                }
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::TogglePluginRegionVisibility {
                panel_unique_id,
                region_id,
            } => {
                if let Some(panel) = self.state.plugin_panels.get_mut(&panel_unique_id)
                    && let Some(entry) = panel.regions.iter_mut().find(|e| e.region_id == region_id)
                {
                    entry.visible = !entry.visible;
                    self.state.revision += 1;
                }
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::RemovePluginRegion {
                panel_unique_id,
                region_id,
            } => {
                if let Some(panel) = self.state.plugin_panels.get_mut(&panel_unique_id) {
                    let prev_len = panel.regions.len();
                    panel.regions.retain(|e| e.region_id != region_id);
                    if panel.regions.len() != prev_len {
                        if panel.selected_region_id.as_deref() == Some(region_id.as_str()) {
                            panel.selected_region_id =
                                panel.regions.last().map(|r| r.region_id.clone());
                        }
                        self.state.revision += 1;
                    }
                }
                CommandResponse::completed(envelope.id, self.state.revision)
            }
            ViewerCommand::ApplyEditStep { op } => {
                let Some(op) = op.sanitized() else {
                    return CommandResponse::completed(envelope.id, self.state.revision);
                };
                self.state.edit.stack.push(op);
                self.state.edit.redo.clear();
                self.refresh_edit_state();
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.data = Some(serde_json::json!({ "edit": self.state.edit }));
                resp
            }
            ViewerCommand::ApplyEdits { request } => {
                let sanitized = request.sanitized();
                if sanitized.ops.is_empty() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "edit stack is empty"),
                    );
                }
                self.state.edit.stack.extend(sanitized.ops);
                self.state.edit.redo.clear();
                self.refresh_edit_state();
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.data = Some(serde_json::json!({ "edit": self.state.edit }));
                resp
            }
            ViewerCommand::UndoEdit => {
                let Some(op) = self.state.edit.stack.pop() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "nothing to undo"),
                    );
                };
                self.state.edit.redo.push(op);
                self.refresh_edit_state();
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.data = Some(serde_json::json!({ "edit": self.state.edit }));
                resp
            }
            ViewerCommand::RedoEdit => {
                let Some(op) = self.state.edit.redo.pop() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "nothing to redo"),
                    );
                };
                self.state.edit.stack.push(op);
                self.refresh_edit_state();
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.data = Some(serde_json::json!({ "edit": self.state.edit }));
                resp
            }
            ViewerCommand::ResetEdits => {
                self.state.edit.stack.clear();
                self.state.edit.redo.clear();
                self.refresh_edit_state();
                let mut resp =
                    CommandResponse::accepted(envelope.id, self.state.revision, "edits-reset");
                resp.data = Some(serde_json::json!({ "edit": self.state.edit }));
                resp
            }
            ViewerCommand::SaveEditedInPlace => self.execute_save_in_place(envelope.id, None),
            ViewerCommand::ApplyColorInPlace { color } => {
                let params = edit::color_params_of(&color);
                if params.is_identity() {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_INVALID_REQUEST, "no color adjustments to apply"),
                    );
                }
                self.execute_save_in_place(envelope.id, Some(&params))
            }
            ViewerCommand::ExportImage { request } => {
                let Some(source) = self.edit_source() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_NOT_READY, "image content is not ready"),
                    );
                };
                let request = self.effective_export_request(request);
                let color = edit::requested_color(&request.edits);
                match edit::export_image(&source, &request, color.as_ref()) {
                    Ok(result) => {
                        let entry = edit::journal_entry_for_export(&result, None, color.as_ref());
                        let checksum = entry.checksum();
                        self.state.edit.last_export = Some(result.clone());
                        self.state.revision += 1;
                        let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                        resp.message = Some(format!("exported:{}", result.path));
                        resp.data = Some(serde_json::json!({
                            "result": result,
                            "journal": entry,
                            "checksum": checksum,
                        }));
                        resp
                    }
                    Err(message) => CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new("io_error", message),
                    ),
                }
            }
            ViewerCommand::PrintImage { request } => {
                let Some(source) = self.edit_source() else {
                    return CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new(ERR_NOT_READY, "image content is not ready"),
                    );
                };
                let request = self.effective_print_request(request);
                let scratch = self.plugin_snapshot_root.join("print");
                let color = edit::requested_color(&request.edits);
                match edit::print_image(&source, &request, color.as_ref(), &scratch) {
                    Ok((result, kept_pdf)) => {
                        let entry = edit::journal_entry_for_export(
                            &result,
                            request.printer.as_deref(),
                            color.as_ref(),
                        );
                        let checksum = entry.checksum();
                        self.state.edit.last_export = Some(result.clone());
                        self.state.revision += 1;
                        let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                        resp.message = Some("print-submitted".to_owned());
                        resp.data = Some(serde_json::json!({
                            "result": result,
                            "journal": entry,
                            "checksum": checksum,
                            "printer": request.printer,
                            "pdf_path": kept_pdf,
                            "job": result.path,
                        }));
                        resp
                    }
                    Err(message) => CommandResponse::failed(
                        envelope.id,
                        self.state.revision,
                        ProtocolError::new("toolchain_error", message),
                    ),
                }
            }
            ViewerCommand::PrintDestinations { refresh } => {
                if refresh || self.state.print_destinations.is_none() {
                    let dests = edit::discover_print_destinations();
                    self.state.print_destinations = Some(dests);
                }
                self.state.revision += 1;
                let mut resp = CommandResponse::completed(envelope.id, self.state.revision);
                resp.data = Some(serde_json::json!({
                    "destinations": self.state.print_destinations.clone().unwrap_or_default(),
                }));
                resp
            }
            ViewerCommand::FocusWindow | ViewerCommand::ActivateWindow { .. } => {
                CommandResponse::completed(envelope.id, self.state.revision)
            }
        }
    }

    fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
        match query {
            ViewerQuery::State => Ok(serde_json::to_value(&self.state).unwrap_or_default()),
            ViewerQuery::NormalizedState => {
                Ok(serde_json::to_value(self.state.normalized()).unwrap_or_default())
            }
            ViewerQuery::Schema => Ok(protocol_schemas()),
            ViewerQuery::IoDiagnostics => {
                Ok(serde_json::to_value(self.io_gate.diagnostics()).unwrap_or_default())
            }
            ViewerQuery::Config => Ok(serde_json::to_value(&self.config).unwrap_or_default()),
            ViewerQuery::SupportedFormats => {
                let specs: Vec<serde_json::Value> = SUPPORTED_IMAGE_SPECS
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "id": s.id,
                            "label": s.label,
                            "family": s.family,
                            "extensions": s.extensions,
                            "mime_types": s.mime_types,
                        })
                    })
                    .collect();
                Ok(serde_json::json!({
                    "formats": specs,
                    "desktop_mime_types": viewer_desktop_mime_string(),
                }))
            }
            ViewerQuery::FilmstripStatus => {
                let Some(slot) = &self.filmstrip_diag else {
                    return Err(ProtocolError::new(
                        ERR_UNSUPPORTED,
                        "filmstrip diagnostics are unavailable in headless mode",
                    ));
                };
                let diag = slot.read().map(|g| g.clone()).unwrap_or_default();
                Ok(serde_json::to_value(diag).unwrap_or_default())
            }
            ViewerQuery::Plugins => Ok(serde_json::to_value(
                self.plugins.catalog().cloned().unwrap_or_default(),
            )
            .unwrap_or_default()),
            ViewerQuery::Edits => Ok(serde_json::to_value(&self.state.edit).unwrap_or_default()),
            ViewerQuery::PrintDestinations => Ok(serde_json::to_value(
                self.state.print_destinations.clone().unwrap_or_default(),
            )
            .unwrap_or_default()),
            ViewerQuery::ViewportDiagnostics => {
                let Some(slot) = &self.viewport_diag else {
                    return Err(ProtocolError::new(
                        ERR_UNSUPPORTED,
                        "viewport diagnostics are unavailable in headless mode",
                    ));
                };
                let diag = slot.read().map(|g| g.clone()).unwrap_or_default();
                Ok(serde_json::to_value(diag).unwrap_or_default())
            }
        }
    }

    fn on_dispatch_done(
        &mut self,
        envelope: &Envelope<Self::Command>,
        response: &CommandResponse,
        ctx: &RuntimeContext<Self>,
    ) {
        let focus_req = match &envelope.command {
            ViewerCommand::FocusWindow => Some(None),
            ViewerCommand::ActivateWindow { activation_token } => Some(activation_token.clone()),
            _ => None,
        };
        if let Some(token) = focus_req
            && response.ok
            && let Some(hook) = &self.focus_hook
        {
            hook(token);
        }
        if response.ok
            && !matches!(
                envelope.command,
                ViewerCommand::FocusWindow | ViewerCommand::ActivateWindow { .. }
            )
        {
            ctx.emit_event(ViewerEvent::StateChanged {
                revision: self.state.revision,
                current_index: self.state.current_index,
            });
        }

        if self.pending_plugin_job.is_some() {
            self.spawn_pending_plugin_job(ctx);
        }

        // 1. Always launch Foreground main-image decode FIRST so it claims the reserved
        //    VolumeIoGate foreground slot BEFORE any background directory scan task runs!
        self.spawn_pending_decode(ctx);

        // 2. Launch cooperative background sibling directory scan (automatically deferred on
        //    Conservative HDD/FUSE volumes by VolumeIoGate until Foreground read finishes!).
        self.spawn_pending_scan(ctx);
        self.schedule_reader_work(ctx);
    }

    fn handle_custom(&mut self, msg: Self::Custom, ctx: &RuntimeContext<Self>) {
        match msg {
            ViewerCustomMsg::DecodeCompleted {
                job_id,
                item_id,
                path: _,
                display_path,
                elapsed_ms,
                volume_id,
                result,
            } => {
                if elapsed_ms > 0.0 && result.is_ok() {
                    self.io_gate.observe_io_latency(volume_id, elapsed_ms);
                }
                if let Some(ev) =
                    self.apply_decode_outcome(job_id, item_id, display_path, elapsed_ms, result)
                {
                    ctx.emit_event(ev);
                }
                self.spawn_pending_prefetch(ctx);
                self.schedule_reader_work(ctx);
            }
            ViewerCustomMsg::DirectoryScanCompleted {
                collection_epoch,
                anchor_item_id,
                anchor_path,
                anchor_display,
                result,
            } => {
                if let Some(ev) = self.apply_directory_scan(
                    collection_epoch,
                    anchor_item_id,
                    anchor_path,
                    anchor_display,
                    result,
                ) {
                    ctx.emit_event(ev);
                }
                self.spawn_pending_prefetch(ctx);
                self.schedule_reader_work(ctx);
            }
            ViewerCustomMsg::PrefetchCompleted {
                collection_epoch,
                path,
                image,
            } => {
                if collection_epoch == self.state.collection_epoch {
                    self.prefetch_slot = Some((collection_epoch, path, image));
                }
            }
            ViewerCustomMsg::ReaderDimensionsProbed {
                collection_epoch,
                dims,
            } => {
                self.reader_probe_inflight = false;
                if collection_epoch == self.state.collection_epoch && !dims.is_empty() {
                    self.reader_hub
                        .record_dimensions_batch(collection_epoch, &dims);
                    self.trigger_repaint_hook();
                }
                self.schedule_reader_work(ctx);
            }
            ViewerCustomMsg::ReaderPageDecoded {
                collection_epoch,
                item_id,
                display_path,
                elapsed_ms,
                volume_id,
                result,
            } => {
                self.active_reader_decodes.remove(&item_id);
                if elapsed_ms > 0.0 && result.is_ok() {
                    self.io_gate.observe_io_latency(volume_id, elapsed_ms);
                }
                if collection_epoch == self.state.collection_epoch
                    && let Ok(decoded) = result
                {
                    let frame = Arc::new(ActiveDecodedFrame {
                        content_generation: self.state.content_generation.max(1),
                        revision: self.state.revision,
                        item_id: Some(item_id),
                        path: display_path,
                        decode_ms: elapsed_ms,
                        image: decoded,
                    });
                    self.reader_hub.insert_frame(collection_epoch, frame);
                    self.trigger_repaint_hook();
                }
                self.schedule_reader_work(ctx);
            }
            ViewerCustomMsg::ReaderDemandTick => {
                self.schedule_reader_work(ctx);
            }
            ViewerCustomMsg::PluginTick { tick } => {
                self.apply_plugin_tick(tick, ctx);
            }
        }
    }
}

impl ViewerCore {
    fn spawn_pending_decode(&mut self, ctx: &RuntimeContext<Self>) {
        let Some(job) = self.pending_decode.take() else {
            return;
        };
        // Check directional prefetch cache first!
        if let Some((epoch, cached_path, cached_img)) = self.prefetch_slot.take()
            && epoch == self.state.collection_epoch
            && cached_path == job.path
        {
            self.io_gate.record_prefetch_hit();
            let sender = ctx.custom_sender();
            tokio::spawn(async move {
                let _ = sender
                    .send(ViewerCustomMsg::DecodeCompleted {
                        job_id: job.job_id,
                        item_id: job.item_id,
                        path: job.path,
                        display_path: job.display_path,
                        elapsed_ms: 0.0,
                        volume_id: 0,
                        result: Ok(cached_img),
                    })
                    .await;
            });
            return;
        }

        let sender = ctx.custom_sender();
        let gate = self.io_gate.clone();
        let latest = self.latest_job_id.clone();
        let budget = self.decode_budget();
        let auto_orient = self.config.decode.auto_orient_exif;

        tokio::spawn(async move {
            let vol = gate.resolve_volume(&job.path);
            let Some(_fg_permit) = gate.acquire_foreground_for_volume(vol.volume_id).await else {
                return;
            };
            if latest.load(Ordering::SeqCst) != job.job_id {
                let _ = sender
                    .send(ViewerCustomMsg::DecodeCompleted {
                        job_id: job.job_id,
                        item_id: job.item_id,
                        path: job.path,
                        display_path: job.display_path,
                        elapsed_ms: 0.0,
                        volume_id: vol.volume_id,
                        result: Err(ImageCodecError::Io {
                            path: String::new(),
                            reason: "superseded".to_owned(),
                        }),
                    })
                    .await;
                return;
            }
            let t0 = Instant::now();
            let p = job.path.clone();
            let res = tokio::task::spawn_blocking(move || {
                decode_image_with_budget(&p, &budget, auto_orient)
            })
            .await
            .unwrap_or_else(|e| {
                Err(ImageCodecError::CorruptImage(format!(
                    "decode worker panicked: {e}"
                )))
            });
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let _ = sender
                .send(ViewerCustomMsg::DecodeCompleted {
                    job_id: job.job_id,
                    item_id: job.item_id,
                    path: job.path,
                    display_path: job.display_path,
                    elapsed_ms,
                    volume_id: vol.volume_id,
                    result: res,
                })
                .await;
        });
    }

    fn spawn_pending_scan(&mut self, ctx: &RuntimeContext<Self>) {
        let Some(scan_job) = self.pending_scan.take() else {
            return;
        };
        let sender = ctx.custom_sender();
        let gate = self.io_gate.clone();
        let scanner = self.scanner.clone();

        tokio::spawn(async move {
            let Some(_bg_permit) = gate
                .acquire_background(
                    &scan_job.parent_dir,
                    BackgroundWorkKind::Scan,
                    &scan_job.cancel,
                )
                .await
            else {
                return;
            };
            if scan_job.cancel.load(Ordering::Relaxed) {
                return;
            }
            let dir = scan_job.parent_dir.clone();
            let cancel_tok = scan_job.cancel.clone();
            let res =
                tokio::task::spawn_blocking(move || scanner.scan_siblings(&dir, &cancel_tok)).await;

            match res {
                Ok(Ok(files)) => {
                    let _ = sender
                        .send(ViewerCustomMsg::DirectoryScanCompleted {
                            collection_epoch: scan_job.collection_epoch,
                            anchor_item_id: scan_job.anchor_item_id,
                            anchor_path: scan_job.anchor_path,
                            anchor_display: scan_job.anchor_display,
                            result: Ok(files),
                        })
                        .await;
                }
                Ok(Err(ScanError::Cancelled)) => {}
                Ok(Err(ScanError::Io(e))) => {
                    let _ = sender
                        .send(ViewerCustomMsg::DirectoryScanCompleted {
                            collection_epoch: scan_job.collection_epoch,
                            anchor_item_id: scan_job.anchor_item_id,
                            anchor_path: scan_job.anchor_path,
                            anchor_display: scan_job.anchor_display,
                            result: Err(e.to_string()),
                        })
                        .await;
                }
                Err(e) => {
                    let _ = sender
                        .send(ViewerCustomMsg::DirectoryScanCompleted {
                            collection_epoch: scan_job.collection_epoch,
                            anchor_item_id: scan_job.anchor_item_id,
                            anchor_path: scan_job.anchor_path,
                            anchor_display: scan_job.anchor_display,
                            result: Err(format!("scan worker panicked: {e}")),
                        })
                        .await;
                }
            }
        });
    }

    /// Snapshot source backed by the decoded frame shared with the renderer.
    fn spawn_pending_plugin_job(&mut self, ctx: &RuntimeContext<Self>) {
        let Some(pending) = self.pending_plugin_job.take() else {
            return;
        };
        let panel_unique_id = pending
            .request
            .panel_id
            .as_deref()
            .map(|pid| plugin_contrib_id(&pending.request.plugin_id, pid));
        let Some(frame) = self.frames.latest() else {
            self.fail_plugin_job(
                panel_unique_id.as_deref(),
                pending.request.target_region_id.as_deref(),
                "image content is not ready",
                true,
            );
            return;
        };
        if frame.content_generation != pending.content_generation
            || frame.content_generation != self.state.content_generation
        {
            self.fail_plugin_job(
                panel_unique_id.as_deref(),
                pending.request.target_region_id.as_deref(),
                "image changed before the plugin action started",
                true,
            );
            return;
        }
        let snapshot_source = pending.request.region.as_ref().map(|_| {
            let width = frame.image.width;
            let height = frame.image.height;
            let rgba8 = frame.image.rgba8.clone();
            let pyramid = frame.image.pyramid.as_ref().map(|levels| {
                levels
                    .iter()
                    .map(|level| (level.width, level.height, level.rgba8.clone()))
                    .collect::<Vec<_>>()
            });
            plugin_host::FrameSnapshotSource::new(width, height, rgba8, pyramid)
        });
        let snapshot_root = self.plugin_snapshot_root.clone();
        let repaint = self.repaint_hook.clone();
        let sender = ctx.custom_sender();
        let mut host = PluginHost::new(snapshot_root);
        let profile = if cfg!(debug_assertions) {
            Some("dev")
        } else {
            None
        };
        host.ensure_discovered(false, profile);
        host.set_limits(MAX_SNAPSHOT_BYTES, std::time::Duration::from_secs(120));
        let started = host.start_action_job(
            &pending.request,
            &pending.materials,
            snapshot_source
                .as_ref()
                .map(|s| s as &dyn plugin_host::RegionSnapshotSource),
            pending.source_file_path.as_deref(),
            pending.content_generation,
        );
        if let Err(err) = started {
            self.fail_plugin_job(
                panel_unique_id.as_deref(),
                pending.request.target_region_id.as_deref(),
                &err,
                true,
            );
            return;
        }
        self.plugin_tick_inflight = true;
        tokio::spawn(async move {
            loop {
                match host.tick() {
                    Some(tick) => {
                        let terminal = matches!(tick, PluginTick::Finished { .. });
                        if sender
                            .send(ViewerCustomMsg::PluginTick { tick })
                            .await
                            .is_err()
                        {
                            return;
                        }
                        if let Some(hook) = &repaint {
                            hook();
                        }
                        if terminal {
                            return;
                        }
                    }
                    None => match host.wait().await {
                        Some(tick) => {
                            let terminal = matches!(tick, PluginTick::Finished { .. });
                            let _ = sender.send(ViewerCustomMsg::PluginTick { tick }).await;
                            if let Some(hook) = &repaint {
                                hook();
                            }
                            if terminal {
                                return;
                            }
                        }
                        None => return,
                    },
                }
            }
        });
    }

    fn fail_plugin_job(
        &mut self,
        panel_unique_id: Option<&str>,
        region_id: Option<&str>,
        message: &str,
        reset_tool: bool,
    ) {
        self.plugin_tick_inflight = false;
        let status = PluginJobStatus::Failed {
            code: "plugin_unavailable".to_owned(),
            message: message.to_owned(),
        };
        self.state.active_plugin_job = Some(status.clone());
        if let Some(puid) = panel_unique_id {
            if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                panel.active_job = Some(status.clone());
            }
            self.sync_panel_region_outcome(Some(puid), region_id, &status, None, Some(message));
            self.state.region_tool = if reset_tool {
                RegionToolState::Inactive
            } else {
                RegionToolState::Error {
                    panel_unique_id: puid.to_owned(),
                    message: message.to_owned(),
                }
            };
        } else {
            self.state.region_tool = RegionToolState::Inactive;
        }
        self.state.revision += 1;
    }

    /// Apply a plugin tick: update progress/status, project action outputs, discard stale jobs.
    fn apply_plugin_tick(&mut self, tick: PluginTick, ctx: &RuntimeContext<Self>) {
        match tick {
            PluginTick::Progress {
                job_id,
                plugin_id,
                panel_unique_id,
                progress,
            } => {
                let status = PluginJobStatus::Running {
                    stage: progress.stage,
                    message: progress.message,
                    percent: Some(progress.percent),
                };
                self.state.active_plugin_job = Some(status.clone());
                if let Some(puid) = panel_unique_id.as_deref() {
                    if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                        panel.active_job = Some(status.clone());
                    }
                    if matches!(
                        self.state.region_tool,
                        RegionToolState::Pending { .. } | RegionToolState::Armed { .. }
                    ) {
                        self.state.region_tool = RegionToolState::Pending {
                            panel_unique_id: puid.to_owned(),
                            job_id: job_id.clone(),
                        };
                    }
                }
                self.state.revision += 1;
                ctx.emit_event(ViewerEvent::PluginJobUpdated {
                    revision: self.state.revision,
                    job_id,
                    plugin_id,
                    status,
                });
            }
            PluginTick::Finished {
                job_id,
                plugin_id,
                action_id: _,
                panel_id,
                panel_unique_id,
                region_id,
                preview,
                generation,
                content_generation,
                outcome,
            } => {
                self.plugin_tick_inflight = false;
                if content_generation != self.state.content_generation
                    || generation < self.plugins.latest_generation()
                {
                    return;
                }
                let status = match outcome {
                    plugin_host::JobOutcome::ActionResult(result) => {
                        self.apply_plugin_action_result(
                            &job_id,
                            &plugin_id,
                            panel_id.as_deref(),
                            panel_unique_id.as_deref(),
                            region_id.as_deref(),
                            *result,
                        );
                        self.spawn_pending_decode(ctx);
                        self.spawn_pending_scan(ctx);
                        PluginJobStatus::Done
                    }
                    plugin_host::JobOutcome::Failed { code, message } => {
                        let status = PluginJobStatus::Failed {
                            code,
                            message: message.clone(),
                        };
                        if let Some(puid) = panel_unique_id.as_deref() {
                            if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                                panel.active_job = Some(status.clone());
                            }
                            self.sync_panel_region_outcome(
                                Some(puid),
                                region_id.as_deref(),
                                &status,
                                None,
                                Some(&message),
                            );
                            if region_id.is_some() {
                                self.state.region_tool = RegionToolState::Error {
                                    panel_unique_id: puid.to_owned(),
                                    message: message.clone(),
                                };
                            }
                        }
                        status
                    }
                    plugin_host::JobOutcome::Cancelled => {
                        if region_id.is_some() {
                            self.state.region_tool = RegionToolState::Inactive;
                        }
                        if let Some(puid) = panel_unique_id.as_deref() {
                            if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                                panel.active_job = Some(PluginJobStatus::Cancelled);
                            }
                            self.sync_panel_region_outcome(
                                Some(puid),
                                region_id.as_deref(),
                                &PluginJobStatus::Cancelled,
                                None,
                                None,
                            );
                        }
                        PluginJobStatus::Cancelled
                    }
                };
                if preview && let PluginJobStatus::Done = status {
                    self.state.revision += 1;
                    return;
                }
                self.state.active_plugin_job = Some(status.clone());
                self.state.revision += 1;
                ctx.emit_event(ViewerEvent::PluginJobUpdated {
                    revision: self.state.revision,
                    job_id,
                    plugin_id,
                    status,
                });
            }
        }
    }

    /// Explicit, cancellable plugin action for CLI/headless/MCP callers: runs synchronously
    /// through the shared `PluginHost` and updates `ViewerState` identically to the GUI path.
    pub fn run_plugin_action_blocking(
        &mut self,
        request: &ViewerPluginActionRequest,
        snapshot: Option<&dyn plugin_host::RegionSnapshotSource>,
    ) -> Result<fw_protocol::plugin::PluginActionResult, String> {
        let profile = if cfg!(debug_assertions) {
            Some("dev")
        } else {
            None
        };
        self.plugins.ensure_discovered(false, profile);
        self.state.plugin_catalog = self.plugins.catalog().cloned();

        let mut clean = request.sanitized();
        if let Some(pending) = self.pending_plugin_job.take()
            && clean.target_region_id.is_none()
            && pending.request.plugin_id == clean.plugin_id
            && pending.request.panel_id == clean.panel_id
        {
            clean.target_region_id = pending.request.target_region_id;
        }
        let panel_ids = self.resolve_panel_ids_for_request(&clean);
        if let Some((ref pid, ref puid)) = panel_ids {
            if clean.panel_id.is_none() {
                clean.panel_id = Some(pid.clone());
            }
            if !clean.preview && clean.region.is_some() {
                let plugin_id = clean.plugin_id.clone();
                let _ = self.ensure_panel_region_entry(puid, &plugin_id, pid, &mut clean);
            } else {
                let panel = self.ensure_panel_state_mut(puid, &clean.plugin_id, pid);
                panel.active_job = Some(PluginJobStatus::Queued);
            }
            self.state.active_region_panel_id = Some(puid.clone());
        }

        let document_id = self.state.current_path.clone().unwrap_or_default();
        let title = std::path::Path::new(&document_id)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned);
        let img_info = self.state.image_info.clone();
        let virtual_entry = self.current_entry_is_virtual();
        let source_file_path = self.current_source_file_path();
        let materials = viewer_protocol::plugin::PluginActionMaterials {
            request: clean.clone(),
            document_id,
            title,
            format: img_info.as_ref().map(|i| i.format.clone()),
            width: img_info.as_ref().map(|i| i.width),
            height: img_info.as_ref().map(|i| i.height),
            page_index: self.state.current_index.unwrap_or(0),
            page_count: self.entries.len(),
            orientation_applied: true,
            virtual_entry,
        };
        let job_id = self.plugins.start_action_job(
            &clean,
            &materials,
            snapshot,
            source_file_path.as_deref(),
            self.state.content_generation,
        )?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while std::time::Instant::now() < deadline {
            match self.plugins.tick() {
                Some(PluginTick::Progress { .. }) => continue,
                Some(PluginTick::Finished {
                    job_id,
                    plugin_id,
                    panel_id,
                    panel_unique_id,
                    region_id,
                    outcome,
                    ..
                }) => {
                    let status = match outcome {
                        plugin_host::JobOutcome::ActionResult(result) => {
                            let res = *result;
                            self.apply_plugin_action_result(
                                &job_id,
                                &plugin_id,
                                panel_id.as_deref(),
                                panel_unique_id.as_deref(),
                                region_id.as_deref(),
                                res.clone(),
                            );
                            if let Some(job) = self.pending_decode.take() {
                                let budget = self.decode_budget();
                                let decoded = decode_image_with_budget(
                                    &job.path,
                                    &budget,
                                    self.config.decode.auto_orient_exif,
                                );
                                let _ = self.apply_decode_outcome(
                                    job.job_id,
                                    job.item_id,
                                    job.display_path,
                                    0.0,
                                    decoded,
                                );
                            }
                            self.state.active_plugin_job = Some(PluginJobStatus::Done);
                            self.state.revision += 1;
                            return Ok(res);
                        }
                        plugin_host::JobOutcome::Failed { code, message } => {
                            let st = PluginJobStatus::Failed {
                                code,
                                message: message.clone(),
                            };
                            if let Some(puid) = panel_unique_id.as_deref() {
                                if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                                    panel.active_job = Some(st.clone());
                                }
                                self.sync_panel_region_outcome(
                                    Some(puid),
                                    region_id.as_deref(),
                                    &st,
                                    None,
                                    Some(&message),
                                );
                                if region_id.is_some() {
                                    self.state.region_tool = RegionToolState::Error {
                                        panel_unique_id: puid.to_owned(),
                                        message: message.clone(),
                                    };
                                }
                            }
                            st
                        }
                        plugin_host::JobOutcome::Cancelled => {
                            if region_id.is_some() {
                                self.state.region_tool = RegionToolState::Inactive;
                            }
                            if let Some(puid) = panel_unique_id.as_deref() {
                                if let Some(panel) = self.state.plugin_panels.get_mut(puid) {
                                    panel.active_job = Some(PluginJobStatus::Cancelled);
                                }
                                self.sync_panel_region_outcome(
                                    Some(puid),
                                    region_id.as_deref(),
                                    &PluginJobStatus::Cancelled,
                                    None,
                                    None,
                                );
                            }
                            PluginJobStatus::Cancelled
                        }
                    };
                    let err = match &status {
                        PluginJobStatus::Failed { code, message } => format!("{code}: {message}"),
                        _ => "cancelled".to_owned(),
                    };
                    self.state.active_plugin_job = Some(status);
                    self.state.revision += 1;
                    return Err(err);
                }
                None => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
        Err(format!("plugin job {job_id} timed out"))
    }

    pub fn plugin_host(&self) -> &PluginHost {
        &self.plugins
    }

    pub fn plugin_host_mut(&mut self) -> &mut PluginHost {
        &mut self.plugins
    }

    fn ensure_reader_demand_listener(&mut self, ctx: &RuntimeContext<Self>) {
        if self.reader_listener_spawned {
            return;
        }
        self.reader_listener_spawned = true;
        let notify = self.reader_hub.demand_notify.clone();
        let shutdown = self.reader_shutdown.clone();
        let sender = ctx.custom_sender();
        tokio::spawn(async move {
            loop {
                notify.notified().await;
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                if sender
                    .send(ViewerCustomMsg::ReaderDemandTick)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    fn schedule_reader_work(&mut self, ctx: &RuntimeContext<Self>) {
        self.ensure_reader_demand_listener(ctx);
        if self.state.view_mode == ViewerViewMode::Single || self.entries.is_empty() {
            return;
        }
        let epoch = self.state.collection_epoch;

        // 1. Cooperative batched header probing (`probe_oriented_dimensions`) so Dual spreads and
        //    Manhwa aspect placeholders resolve fast without decoding off-screen full pixels.
        if !self.reader_probe_inflight {
            let dims_now = self.entry_dimensions();
            let cur = self
                .state
                .current_index
                .unwrap_or(0)
                .min(self.entries.len() - 1);
            let mut indices: Vec<usize> = (0..self.entries.len()).collect();
            indices.sort_by_key(|&i| i.abs_diff(cur));

            let mut to_probe: Vec<(u64, PathBuf)> = Vec::new();
            for idx in indices {
                let e = &self.entries[idx];
                if dims_now.get(idx).and_then(|d| *d).is_none()
                    && !self.reader_probed_ids.contains(&e.id)
                {
                    self.reader_probed_ids.insert(e.id);
                    to_probe.push((e.id, e.path.clone()));
                    if to_probe.len() >= 24 {
                        break;
                    }
                }
            }

            if !to_probe.is_empty() {
                self.reader_probe_inflight = true;
                let sender = ctx.custom_sender();
                let gate = self.io_gate.clone();
                let limits = self.limits;
                let auto_orient = self.config.decode.auto_orient_exif;
                let cancel = Arc::new(AtomicBool::new(false));
                let first_path = to_probe[0].1.clone();
                tokio::spawn(async move {
                    let Some(_permit) = gate
                        .acquire_background(&first_path, BackgroundWorkKind::Scan, &cancel)
                        .await
                    else {
                        let _ = sender
                            .send(ViewerCustomMsg::ReaderDimensionsProbed {
                                collection_epoch: epoch,
                                dims: Vec::new(),
                            })
                            .await;
                        return;
                    };
                    let probed = tokio::task::spawn_blocking(move || {
                        let mut out = Vec::with_capacity(to_probe.len());
                        for (id, p) in to_probe {
                            if let Ok(d) = probe_oriented_dimensions(&p, &limits, auto_orient) {
                                out.push((id, d));
                            }
                        }
                        out
                    })
                    .await
                    .unwrap_or_default();
                    let _ = sender
                        .send(ViewerCustomMsg::ReaderDimensionsProbed {
                            collection_epoch: epoch,
                            dims: probed,
                        })
                        .await;
                });
            }
        }

        // 2. Bounded on-demand decode of Dual spread partner or visible Manhwa viewport pages.
        let mut target_indices: Vec<usize> = Vec::new();
        match self.state.view_mode {
            ViewerViewMode::Dual => {
                let dims = self.entry_dimensions();
                let (l_idx, r_idx) = dual_spread_slots(
                    self.entries.len(),
                    &dims,
                    self.state.current_index,
                    self.state.manga_cover_separate,
                    self.state.manga_rtl,
                );
                if let Some(li) = l_idx {
                    target_indices.push(li);
                }
                if let Some(ri) = r_idx {
                    target_indices.push(ri);
                }
            }
            ViewerViewMode::Vertical => {
                let demanded = self.reader_hub.demanded_items(epoch);
                if demanded.is_empty() {
                    let cur = self
                        .state
                        .current_index
                        .unwrap_or(0)
                        .min(self.entries.len() - 1);
                    for offset in 0..=2usize {
                        if let Some(idx) = cur.checked_add(offset)
                            && idx < self.entries.len()
                        {
                            target_indices.push(idx);
                        }
                    }
                } else {
                    for id in demanded {
                        if let Some(idx) = self.entries.iter().position(|e| e.id == id) {
                            target_indices.push(idx);
                        }
                    }
                }
            }
            ViewerViewMode::Single => {}
        }

        let max_inflight = 2usize;
        for idx in target_indices {
            if self.active_reader_decodes.len() >= max_inflight {
                break;
            }
            let entry = &self.entries[idx];
            if self.state.view_mode == ViewerViewMode::Dual
                && self.state.active_item_id == Some(entry.id)
            {
                continue;
            }
            let (has_frame, _) = self.reader_hub.has_frame_or_dims(epoch, entry.id);
            if has_frame || self.active_reader_decodes.contains(&entry.id) {
                continue;
            }
            self.active_reader_decodes.insert(entry.id);
            let item_id = entry.id;
            let path = entry.path.clone();
            let display_path = entry.display_path.clone();
            let sender = ctx.custom_sender();
            let gate = self.io_gate.clone();
            let budget = self.decode_budget();
            let auto_orient = self.config.decode.auto_orient_exif;
            tokio::spawn(async move {
                let vol = gate.resolve_volume(&path);
                let Some(_fg) = gate.acquire_foreground_for_volume(vol.volume_id).await else {
                    let _ = sender
                        .send(ViewerCustomMsg::ReaderPageDecoded {
                            collection_epoch: epoch,
                            item_id,
                            display_path,
                            elapsed_ms: 0.0,
                            volume_id: vol.volume_id,
                            result: Err(ImageCodecError::Io {
                                path: String::new(),
                                reason: "cancelled".to_owned(),
                            }),
                        })
                        .await;
                    return;
                };
                let t0 = Instant::now();
                let p = path.clone();
                let res = tokio::task::spawn_blocking(move || {
                    decode_image_with_budget(&p, &budget, auto_orient)
                })
                .await
                .unwrap_or_else(|e| {
                    Err(ImageCodecError::CorruptImage(format!(
                        "reader decode panicked: {e}"
                    )))
                });
                let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let _ = sender
                    .send(ViewerCustomMsg::ReaderPageDecoded {
                        collection_epoch: epoch,
                        item_id,
                        display_path,
                        elapsed_ms,
                        volume_id: vol.volume_id,
                        result: res,
                    })
                    .await;
            });
        }
    }

    fn spawn_pending_prefetch(&mut self, ctx: &RuntimeContext<Self>) {
        let Some((epoch, path)) = self.pending_prefetch_target.take() else {
            return;
        };
        if let Some(prev) = self.prefetch_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.prefetch_cancel = Some(cancel.clone());
        let gate = self.io_gate.clone();
        let budget = self.decode_budget();
        let auto_orient = self.config.decode.auto_orient_exif;
        let sender = ctx.custom_sender();

        tokio::spawn(async move {
            let Some(_bg) = gate
                .acquire_background(&path, BackgroundWorkKind::Prefetch, &cancel)
                .await
            else {
                return;
            };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let p = path.clone();
            let res = tokio::task::spawn_blocking(move || {
                decode_image_with_budget(&p, &budget, auto_orient)
            })
            .await;
            if let Ok(Ok(img)) = res
                && !cancel.load(Ordering::Relaxed)
            {
                let _ = sender
                    .send(ViewerCustomMsg::PrefetchCompleted {
                        collection_epoch: epoch,
                        path,
                        image: img,
                    })
                    .await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comp_image::encode_png_rgba8;
    use fw_protocol::ClientKind;
    use fw_runtime::CoreRuntime;
    use std::sync::Barrier;

    struct BarrierDelayedScanner {
        release: Arc<Barrier>,
    }

    impl DirectoryScanner for BarrierDelayedScanner {
        fn scan_siblings(
            &self,
            dir: &Path,
            cancel: &AtomicBool,
        ) -> Result<Vec<ScannedFile>, ScanError> {
            self.release.wait();
            RealDirectoryScanner.scan_siblings(dir, cancel)
        }
    }

    #[cfg(unix)]
    fn fixture_plugin_dirs() -> String {
        format!(
            "{}/../../../../scripts/fixtures/plugins",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// Runs `f` with `PHOTON_PLUGIN_DIRS` pointing at the deterministic fixture plugin.
    ///
    /// Env vars are process-global, so plugin-discovery tests in this crate are serialized.
    #[cfg(unix)]
    fn with_fixture_plugin_dirs<T>(f: impl FnOnce() -> T) -> T {
        let _guard = plugin_host::PLUGIN_DIRS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // SAFETY: guarded by `LOCK`, and no other thread reads this var in tests.
        unsafe { std::env::set_var("PHOTON_PLUGIN_DIRS", fixture_plugin_dirs()) };
        let out = f();
        unsafe { std::env::remove_var("PHOTON_PLUGIN_DIRS") };
        out
    }

    fn write_test_png(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("page.png");
        let mut pixels = Vec::with_capacity(64 * 32 * 4);
        for y in 0..32u32 {
            for x in 0..64u32 {
                let v = if (x / 8 + y / 8) % 2 == 0 { 40 } else { 220 };
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let png = encode_png_rgba8(64, 32, &pixels).unwrap();
        std::fs::write(&path, png).unwrap();
        path
    }

    #[test]
    fn export_requests_always_include_the_committed_stack() {
        use viewer_protocol::{
            ViewerEditOp, ViewerExportFormat, ViewerExportOptions, ViewerPdfLayout, ViewerResample,
        };

        let mut handle = ViewerCore::new(DecodeLimits::default(), SharedFrameStore::new(), None);
        handle.state.edit.stack = vec![
            ViewerEditOp::Rotate { quarters: 1 },
            ViewerEditOp::FlipVertical,
        ];

        // A caller that only stages a crop still exports the two applied steps first.
        let request = ViewerExportRequest {
            path: "/tmp/out.png".to_owned(),
            format: ViewerExportFormat::Png,
            quality: 90,
            options: ViewerExportOptions::default(),
            layout: ViewerPdfLayout::default(),
            edits: ViewerEditRequest {
                ops: vec![ViewerEditOp::Crop {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 0.5,
                }],
                include_view_transform: true,
                include_color_adjust: true,
                color: None,
            },
        };
        let merged = handle.effective_export_request(request);
        assert_eq!(
            merged.edits.ops,
            vec![
                ViewerEditOp::Rotate { quarters: 1 },
                ViewerEditOp::FlipVertical,
                ViewerEditOp::Crop {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 0.5,
                },
            ]
        );

        // An empty caller request still exports the committed stack (never a raw copy).
        let plain = ViewerExportRequest {
            path: "/tmp/out.png".to_owned(),
            format: ViewerExportFormat::Png,
            quality: 90,
            options: ViewerExportOptions::default(),
            layout: ViewerPdfLayout::default(),
            edits: ViewerEditRequest::default(),
        };
        assert_eq!(
            handle.effective_export_request(plain).edits.ops,
            vec![
                ViewerEditOp::Rotate { quarters: 1 },
                ViewerEditOp::FlipVertical
            ]
        );

        // Print goes through the same merge, so a printed page matches the exported one.
        let printed = handle.effective_print_request(ViewerPrintRequest {
            printer: None,
            pdf_path: None,
            layout: ViewerPdfLayout::default(),
            edits: ViewerEditRequest {
                ops: vec![ViewerEditOp::Resize {
                    width: 100,
                    height: 50,
                    resample: ViewerResample::Nearest,
                    pad_rgba: None,
                }],
                include_view_transform: true,
                include_color_adjust: true,
                color: None,
            },
            pages: None,
        });
        assert_eq!(printed.edits.ops.len(), 3);

        // Resetting the stack makes the merge a pass-through again.
        handle.state.edit.stack.clear();
        let after_reset = handle.effective_export_request(ViewerExportRequest {
            path: "/tmp/out.png".to_owned(),
            format: ViewerExportFormat::Png,
            quality: 90,
            options: ViewerExportOptions::default(),
            layout: ViewerPdfLayout::default(),
            edits: ViewerEditRequest::default(),
        });
        assert!(after_reset.edits.ops.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn changing_invalidating_plugin_param_cancels_the_in_flight_job() {
        use std::collections::BTreeMap;
        let tmp = std::env::temp_dir().join(format!(
            "photon-plugin-cancel-opts-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let page = write_test_png(&tmp.join("in"));
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::new(DecodeLimits::default(), frames, None);
        let open = core.apply_sync_for_replay(Envelope::new(
            "open",
            ClientKind::Cli,
            ViewerCommand::Open {
                path: page.to_string_lossy().into_owned(),
            },
        ));
        assert!(open.ok);

        with_fixture_plugin_dirs(|| {
            let xdg_dir = tmp.join("xdg_data");
            let prev_xdg = std::env::var_os("XDG_DATA_HOME");
            unsafe { std::env::set_var("XDG_DATA_HOME", &xdg_dir) };

            let queue = |core: &mut ViewerCore, id: &str| {
                let mut params = BTreeMap::new();
                params.insert("mode".to_owned(), serde_json::json!("translate"));
                let request = ViewerPluginActionRequest {
                    plugin_id: "photon.ocr-translate".to_owned(),
                    action_id: "run_ocr_translate".to_owned(),
                    hook: Some(fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION.to_owned()),
                    panel_id: Some("ocr_translate".to_owned()),
                    params,
                    region: Some(viewer_protocol::ViewerRegionSelection {
                        x: 0.1,
                        y: 0.1,
                        width: 0.5,
                        height: 0.5,
                        layout: "single".to_owned(),
                        canvas_x: 0.0,
                        canvas_y: 0.0,
                        canvas_width: 50.0,
                        canvas_height: 50.0,
                    }),
                    target_region_id: None,
                    preview: false,
                };
                let resp = core.dispatch(Envelope::new(
                    id,
                    ClientKind::Cli,
                    ViewerCommand::InvokePluginAction { request },
                ));
                assert!(resp.ok, "queued: {:?}", resp.error);
            };

            // Overlay-only parameter change (invalidates_active_job: false) keeps the job alive.
            queue(&mut core, "queue-1");
            let mut overlay_only = BTreeMap::new();
            overlay_only.insert("show_ocr_overlay".to_owned(), serde_json::json!(false));
            let toggles = core.dispatch(Envelope::new(
                "toggles",
                ClientKind::Cli,
                ViewerCommand::SetPluginParams {
                    plugin_id: "photon.ocr-translate".to_owned(),
                    params: overlay_only,
                    cancel_active: false,
                },
            ));
            assert!(toggles.ok);
            assert_ne!(
                toggles.message.as_deref(),
                Some("plugin-params-applied-job-cancelled"),
                "overlay-only param changes must keep the queued job"
            );
            assert!(core.pending_plugin_job.is_some());

            // Changing `target_language` (`invalidates_active_job: true`) cancels the queued job.
            let mut lang_change = BTreeMap::new();
            lang_change.insert("target_language".to_owned(), serde_json::json!("ja"));
            let changed = core.dispatch(Envelope::new(
                "lang",
                ClientKind::Cli,
                ViewerCommand::SetPluginParams {
                    plugin_id: "photon.ocr-translate".to_owned(),
                    params: lang_change,
                    cancel_active: false,
                },
            ));
            assert!(changed.ok);
            assert_eq!(
                changed.message.as_deref(),
                Some("plugin-params-applied-job-cancelled")
            );
            assert!(core.pending_plugin_job.is_none());
            assert!(matches!(
                core.state().active_plugin_job,
                Some(PluginJobStatus::Cancelled)
            ));
            assert!(core.state().region_tool.is_inactive());

            match prev_xdg {
                Some(v) => unsafe { std::env::set_var("XDG_DATA_HOME", v) },
                None => unsafe { std::env::remove_var("XDG_DATA_HOME") },
            }
        });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn plugin_action_journal_entry_hashes_descriptors_only() {
        let request = ViewerPluginActionRequest {
            plugin_id: "photon.ocr-translate".to_owned(),
            action_id: "run_ocr_translate".to_owned(),
            hook: Some(fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION.to_owned()),
            panel_id: Some("ocr_translate".to_owned()),
            params: Default::default(),
            region: Some(viewer_protocol::ViewerRegionSelection {
                x: 0.1,
                y: 0.2,
                width: 0.3,
                height: 0.4,
                layout: "single".to_owned(),
                canvas_x: 10.0,
                canvas_y: 20.0,
                canvas_width: 30.0,
                canvas_height: 40.0,
            }),
            target_region_id: None,
            preview: false,
        };
        let a = viewer_protocol::plugin::PluginActionJournalEntry::from_request(
            &request,
            fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION,
            "page.png",
            0,
            1,
            false,
        );
        let b = viewer_protocol::plugin::PluginActionJournalEntry::from_request(
            &request,
            fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION,
            "page.png",
            0,
            1,
            false,
        );
        assert_eq!(a.checksum(), b.checksum());
        let mut moved_canvas = request.clone();
        moved_canvas.region.as_mut().unwrap().canvas_x = 999.0;
        assert_eq!(
            a.checksum(),
            viewer_protocol::plugin::PluginActionJournalEntry::from_request(
                &moved_canvas,
                fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION,
                "page.png",
                0,
                1,
                false,
            )
            .checksum()
        );
        let other_page = viewer_protocol::plugin::PluginActionJournalEntry::from_request(
            &request,
            fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION,
            "page.png",
            1,
            1,
            false,
        );
        assert_ne!(a.checksum(), other_page.checksum());
        let mut moved = request.clone();
        moved.region.as_mut().unwrap().x = 0.15;
        assert_ne!(
            a.checksum(),
            viewer_protocol::plugin::PluginActionJournalEntry::from_request(
                &moved,
                fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION,
                "page.png",
                0,
                1,
                false,
            )
            .checksum()
        );
        let json = serde_json::to_string(&a).unwrap();
        assert!(!json.contains("plugins/"));
        assert!(json.contains("\"source_rect\""));
    }

    #[test]
    fn plugin_commands_replayability_respects_boundaries() {
        use fw_protocol::ProtocolCommand;
        assert!(!ViewerCommand::PluginList { refresh: false }.is_replayable());
        assert!(
            !ViewerCommand::CancelPluginJob {
                job_id: None,
                plugin_id: None,
            }
            .is_replayable(),
            "cancelling a job touches the plugin process"
        );
        assert!(
            ViewerCommand::ClearPluginPanelResults {
                panel_unique_id: "plugin:photon.ocr-translate:ocr_translate".to_owned(),
            }
            .is_replayable()
        );
        assert!(
            ViewerCommand::SetPluginPanelTool {
                panel_unique_id: "plugin:photon.ocr-translate:ocr_translate".to_owned(),
                pointer_mode: false,
            }
            .is_replayable()
        );
    }

    #[test]
    fn boot_never_discovers_plugins_or_touches_the_snapshot_root() {
        let tmp = std::env::temp_dir().join(format!(
            "photon-region-boot-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let snapshot_root = tmp.join("cache");
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::with_options(
            ViewerCoreOptions {
                plugin_snapshot_root: Some(snapshot_root.clone()),
                ..Default::default()
            },
            frames,
            None,
        );
        let page = write_test_png(&tmp.join("in"));
        let resp = core.apply_sync_for_replay(Envelope::new(
            "open",
            ClientKind::Cli,
            ViewerCommand::Open {
                path: page.to_string_lossy().into_owned(),
            },
        ));
        assert!(resp.ok);
        // KPI: no registry, no snapshot dir, no process at boot.
        assert!(core.plugin_host().catalog().is_none());
        assert!(!snapshot_root.join("plugin-snapshots").exists());
        assert_eq!(core.state().plugin_catalog, None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn headless_plugin_action_mirrors_gui_state_and_reports_checksum() {
        let tmp = std::env::temp_dir().join(format!(
            "photon-region-headless-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let page = write_test_png(&tmp.join("in"));
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::new(DecodeLimits::default(), frames.clone(), None);
        let open = core.apply_sync_for_replay(Envelope::new(
            "open",
            ClientKind::Cli,
            ViewerCommand::Open {
                path: page.to_string_lossy().into_owned(),
            },
        ));
        assert!(open.ok, "open failed: {:?}", open.error);

        let outcome = with_fixture_plugin_dirs(|| {
            let list = core.apply_sync_for_replay(Envelope::new(
                "list",
                ClientKind::Cli,
                ViewerCommand::PluginList { refresh: false },
            ));
            assert!(list.ok);
            let request = ViewerPluginActionRequest {
                plugin_id: "photon.ocr-translate".to_owned(),
                action_id: "run_ocr_translate".to_owned(),
                hook: Some(fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION.to_owned()),
                panel_id: Some("ocr_translate".to_owned()),
                params: std::collections::BTreeMap::from([(
                    "mode".to_owned(),
                    serde_json::json!("translate"),
                )]),
                region: Some(viewer_protocol::ViewerRegionSelection {
                    x: 0.1,
                    y: 0.1,
                    width: 0.5,
                    height: 0.5,
                    layout: "single".to_owned(),
                    canvas_x: 0.0,
                    canvas_y: 0.0,
                    canvas_width: 100.0,
                    canvas_height: 100.0,
                }),
                target_region_id: None,
                preview: false,
            };
            let run = core.apply_sync_for_replay(Envelope::new(
                "run",
                ClientKind::Cli,
                ViewerCommand::InvokePluginAction {
                    request: request.clone(),
                },
            ));
            assert!(run.ok, "run failed: {:?}", run.error);
            let data = run.data.expect("journal summary attached");
            let frame = frames.latest().expect("decoded frame");
            let source = plugin_host::FrameSnapshotSource::new(
                frame.image.width,
                frame.image.height,
                frame.image.rgba8.clone(),
                None,
            );
            let result = core
                .run_plugin_action_blocking(&request, Some(&source))
                .expect("plugin action");
            (data, result)
        });

        let (data, result) = outcome;
        assert!(data["checksum"].as_str().unwrap().starts_with("fnv1a64:"));
        assert_eq!(data["journal"]["virtual_entry"], false);
        let reg = result.region_result.expect("region result");
        assert_eq!(reg.ocr_blocks.len(), 1);
        assert_eq!(reg.translations.len(), 1);
        assert!(matches!(
            core.state().active_plugin_job,
            Some(PluginJobStatus::Done)
        ));
        assert!(matches!(
            core.state().region_tool,
            RegionToolState::ShowingResult { .. }
        ));
        let panel = core
            .state()
            .plugin_panels
            .get("plugin:photon.ocr-translate:ocr_translate")
            .expect("panel state populated");
        assert_eq!(panel.regions.len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn multi_region_entries_support_select_visibility_retry_and_remove() {
        let tmp = std::env::temp_dir().join(format!(
            "photon-multi-region-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let page = write_test_png(&tmp.join("in"));
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::new(DecodeLimits::default(), frames.clone(), None);
        let open = core.apply_sync_for_replay(Envelope::new(
            "open",
            ClientKind::Cli,
            ViewerCommand::Open {
                path: page.to_string_lossy().into_owned(),
            },
        ));
        assert!(open.ok);
        let frame = frames.latest().expect("frame");
        let source = plugin_host::FrameSnapshotSource::new(
            frame.image.width,
            frame.image.height,
            frame.image.rgba8.clone(),
            None,
        );
        let panel_uid = "plugin:photon.ocr-translate:ocr_translate".to_owned();

        with_fixture_plugin_dirs(|| {
            let mut req1 = ViewerPluginActionRequest {
                plugin_id: "photon.ocr-translate".to_owned(),
                action_id: "run_ocr_translate".to_owned(),
                hook: Some(fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION.to_owned()),
                panel_id: Some("ocr_translate".to_owned()),
                params: std::collections::BTreeMap::from([(
                    "mode".to_owned(),
                    serde_json::json!("translate"),
                )]),
                region: Some(viewer_protocol::ViewerRegionSelection {
                    x: 0.05,
                    y: 0.05,
                    width: 0.3,
                    height: 0.2,
                    layout: "single".to_owned(),
                    canvas_x: 0.0,
                    canvas_y: 0.0,
                    canvas_width: 100.0,
                    canvas_height: 100.0,
                }),
                target_region_id: None,
                preview: false,
            };
            let _ = core
                .run_plugin_action_blocking(&req1, Some(&source))
                .expect("r1");
            req1.region.as_mut().unwrap().x = 0.5;
            let _ = core
                .run_plugin_action_blocking(&req1, Some(&source))
                .expect("r2");

            let panel = core.state().plugin_panels.get(&panel_uid).expect("panel");
            assert_eq!(panel.regions.len(), 2);
            let id1 = panel.regions[0].region_id.clone();
            let id2 = panel.regions[1].region_id.clone();
            assert_eq!(panel.selected_region_id.as_deref(), Some(id2.as_str()));

            // Select region 1 cleanly
            let sel = core.dispatch(Envelope::new(
                "sel-1",
                ClientKind::Cli,
                ViewerCommand::SelectPluginRegion {
                    panel_unique_id: panel_uid.clone(),
                    region_id: id1.clone(),
                },
            ));
            assert!(sel.ok);
            assert_eq!(
                core.state()
                    .plugin_panels
                    .get(&panel_uid)
                    .and_then(|p| p.selected_region_id.as_deref()),
                Some(id1.as_str())
            );

            // Toggle visibility on region 1
            core.dispatch(Envelope::new(
                "eye-1",
                ClientKind::Cli,
                ViewerCommand::TogglePluginRegionVisibility {
                    panel_unique_id: panel_uid.clone(),
                    region_id: id1.clone(),
                },
            ));
            assert!(!core.state().plugin_panels[&panel_uid].regions[0].visible);

            // Retry region 1 in-place
            let mut retry_req = req1.clone();
            retry_req.target_region_id = Some(id1.clone());
            let _ = core
                .run_plugin_action_blocking(&retry_req, Some(&source))
                .expect("retry r1");
            let panel_after = &core.state().plugin_panels[&panel_uid];
            assert_eq!(panel_after.regions.len(), 2);
            assert_eq!(
                panel_after.selected_region_id.as_deref(),
                Some(id1.as_str())
            );

            // Remove region 1 -> selects remaining region 2
            core.dispatch(Envelope::new(
                "rm-1",
                ClientKind::Cli,
                ViewerCommand::RemovePluginRegion {
                    panel_unique_id: panel_uid.clone(),
                    region_id: id1,
                },
            ));
            let panel_final = &core.state().plugin_panels[&panel_uid];
            assert_eq!(panel_final.regions.len(), 1);
            assert_eq!(
                panel_final.selected_region_id.as_deref(),
                Some(id2.as_str())
            );
        });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stale_decode_results_are_dropped_by_generation_guard() {
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::new(DecodeLimits::default(), frames.clone(), None);

        let r1 = core.dispatch(Envelope::new(
            "1",
            ClientKind::Cli,
            ViewerCommand::OpenFiles {
                paths: vec!["a.png".to_owned(), "b.png".to_owned()],
            },
        ));
        assert!(r1.ok);
        let job1 = core.pending_decode.take().unwrap();

        let r2 = core.dispatch(Envelope::new("2", ClientKind::Cli, ViewerCommand::Next));
        assert!(r2.ok);
        let job2 = core.pending_decode.take().unwrap();

        let fake_img = DecodedImage {
            width: 2,
            height: 2,
            overview_width: 2,
            overview_height: 2,
            orientation: 1,
            format: comp_image::ImageFormatKind::Png,
            file_bytes: 32,
            rgba8: Arc::new(vec![255; 16]),
            pyramid: None,
            is_streamed_overview: false,
        };
        assert!(
            core.apply_decode_outcome(
                job1.job_id,
                job1.item_id,
                "a.png".to_owned(),
                0.0,
                Ok(fake_img.clone())
            )
            .is_none()
        );
        assert_eq!(core.stale_drops(), 1);
        assert_eq!(core.state().content_generation, 0);

        let ev = core
            .apply_decode_outcome(
                job2.job_id,
                job2.item_id,
                "b.png".to_owned(),
                0.0,
                Ok(fake_img),
            )
            .unwrap();
        assert!(matches!(
            ev,
            ViewerEvent::ContentReady {
                content_generation: 1,
                ..
            }
        ));
        assert_eq!(core.state().load_status, LoadStatus::Ready);
        assert_eq!(frames.latest().unwrap().path, "b.png");
    }

    #[tokio::test]
    async fn single_file_open_publishes_main_image_before_blocked_directory_scanner_releases() {
        let dir = std::env::temp_dir().join(format!("viewer-zero-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let png = encode_png_rgba8(6, 4, &[20u8, 200, 120, 255].repeat(24)).unwrap();
        let img1 = dir.join("01_first.png");
        let img2 = dir.join("02_target.png");
        let img3 = dir.join("03_last.png");
        std::fs::write(&img1, &png).unwrap();
        std::fs::write(&img2, &png).unwrap();
        std::fs::write(&img3, &png).unwrap();

        let scan_barrier = Arc::new(Barrier::new(2));
        let opts = ViewerCoreOptions {
            scanner: Arc::new(BarrierDelayedScanner {
                release: scan_barrier.clone(),
            }),
            ..ViewerCoreOptions::default()
        };

        let frames = SharedFrameStore::new();
        let handle = CoreRuntime::spawn(ViewerCore::with_options(opts, frames.clone(), None));
        let mut events = handle.subscribe_events();

        // Open single file `02_target.png` while directory scanner is completely blocked!
        let _ = handle
            .dispatch(Envelope::new(
                "open-single",
                ClientKind::Cli,
                ViewerCommand::Open {
                    path: img2.to_string_lossy().into_owned(),
                },
            ))
            .await
            .unwrap();

        // Main image MUST reach ContentReady BEFORE we release scan_barrier!
        loop {
            if let ViewerEvent::ContentReady {
                content_generation,
                width,
                height,
                ..
            } = events.recv().await.unwrap()
            {
                assert_eq!(content_generation, 1);
                assert_eq!((width, height), (6, 4));
                break;
            }
        }
        let snap_before_scan = handle.latest_snapshot();
        assert_eq!(snap_before_scan.load_status, LoadStatus::Ready);
        assert!(snap_before_scan.scan_in_progress);
        assert_eq!(snap_before_scan.playlist.len(), 1);
        let initial_item_id = snap_before_scan.active_item_id.unwrap();

        // Now unblock the delayed directory scanner and verify seamless merge with stable ItemId!
        tokio::task::spawn_blocking(move || {
            scan_barrier.wait();
        })
        .await
        .unwrap();

        loop {
            if let ViewerEvent::DirectoryScanUpdated {
                total_items,
                scan_in_progress,
                ..
            } = events.recv().await.unwrap()
            {
                assert_eq!(total_items, 3);
                assert!(!scan_in_progress);
                break;
            }
        }

        let snap_after_scan = handle.latest_snapshot();
        assert_eq!(snap_after_scan.playlist.len(), 3);
        assert_eq!(snap_after_scan.current_index, Some(1)); // `02_target.png` is at index 1!
        assert_eq!(snap_after_scan.active_item_id, Some(initial_item_id));
        // Main image was NOT re-decoded (`content_generation` stayed 1)!
        assert_eq!(snap_after_scan.content_generation, 1);

        handle.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaving_manhwa_strip_redecodes_the_active_page() {
        let frames = SharedFrameStore::new();
        let mut core = ViewerCore::new(DecodeLimits::default(), frames.clone(), None);

        core.dispatch(Envelope::new(
            "open",
            ClientKind::Cli,
            ViewerCommand::OpenFiles {
                paths: vec!["a.png".to_owned(), "b.png".to_owned()],
            },
        ));
        let first = core.pending_decode.take().unwrap();
        let fake = |w: u32| DecodedImage {
            width: w,
            height: 2,
            overview_width: w,
            overview_height: 2,
            orientation: 1,
            format: comp_image::ImageFormatKind::Png,
            file_bytes: 32,
            rgba8: Arc::new(vec![255; 16]),
            pyramid: None,
            is_streamed_overview: false,
        };
        let _ = core.apply_decode_outcome(
            first.job_id,
            first.item_id,
            first.display_path,
            0.0,
            Ok(fake(2)),
        );
        assert_eq!(frames.latest().unwrap().item_id, Some(first.item_id));

        // Entering the strip must not queue a redundant decode.
        core.dispatch(Envelope::new(
            "manhwa",
            ClientKind::Gui,
            ViewerCommand::SetViewMode {
                mode: ViewerViewMode::Vertical,
            },
        ));
        assert!(core.pending_decode.is_none());

        // Scrolling the strip only moves the cursor, it never decodes.
        core.dispatch(Envelope::new(
            "scroll",
            ClientKind::Gui,
            ViewerCommand::SyncActiveIndex { index: 1 },
        ));
        assert!(core.pending_decode.is_none());
        let second_id = core.state().active_item_id.unwrap();

        // Leaving the strip must re-anchor the canvas to the page under the cursor.
        core.dispatch(Envelope::new(
            "single",
            ClientKind::Gui,
            ViewerCommand::SetViewMode {
                mode: ViewerViewMode::Single,
            },
        ));
        let job = core
            .pending_decode
            .take()
            .expect("leaving manhwa must schedule a decode for the active page");
        assert_eq!(job.item_id, second_id);
        let _ =
            core.apply_decode_outcome(job.job_id, job.item_id, job.display_path, 0.0, Ok(fake(3)));
        let latest = frames.latest().unwrap();
        assert_eq!(latest.item_id, Some(second_id));
        assert_eq!(latest.image.width, 3);
    }

    #[tokio::test]
    async fn async_decode_and_missing_file_error_are_structured() {
        let dir = std::env::temp_dir().join(format!("viewer-core-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ok_file = dir.join("ok.png");
        let png = encode_png_rgba8(4, 3, &[0u8, 255, 0, 255].repeat(12)).unwrap();
        std::fs::write(&ok_file, png).unwrap();

        let frames = SharedFrameStore::new();
        let handle = CoreRuntime::spawn(ViewerCore::new(
            DecodeLimits::default(),
            frames.clone(),
            None,
        ));
        let mut events = handle.subscribe_events();

        let _ = handle
            .dispatch(Envelope::new(
                "open-1",
                ClientKind::Cli,
                ViewerCommand::OpenFiles {
                    paths: vec![
                        ok_file.to_string_lossy().into_owned(),
                        dir.join("missing.png").to_string_lossy().into_owned(),
                    ],
                },
            ))
            .await
            .unwrap();

        loop {
            if let ViewerEvent::ContentReady { width, height, .. } = events.recv().await.unwrap() {
                assert_eq!((width, height), (4, 3));
                break;
            }
        }
        assert_eq!(handle.latest_snapshot().load_status, LoadStatus::Ready);

        let _ = handle
            .dispatch(Envelope::new(
                "next-1",
                ClientKind::Cli,
                ViewerCommand::Next,
            ))
            .await
            .unwrap();
        loop {
            if let ViewerEvent::ContentFailed { error, .. } = events.recv().await.unwrap() {
                assert_eq!(error.code, "file_not_found");
                break;
            }
        }
        assert_eq!(handle.latest_snapshot().load_status, LoadStatus::Error);
        assert!(frames.latest().is_none());

        handle.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn build_minimal_pdf_two_pages() -> Vec<u8> {
        let content1 = b"q 0 0 120 80 re f Q\n";
        let content2 = b"q 0.2 0.6 0.9 rg 0 0 80 120 re f Q\n";
        let objs = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 80] /Contents 5 0 R >>\nendobj\n"
                .to_string(),
            "4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 120] /Contents 6 0 R >>\nendobj\n"
                .to_string(),
            format!(
                "5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
                content1.len(),
                std::str::from_utf8(content1).unwrap()
            ),
            format!(
                "6 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
                content2.len(),
                std::str::from_utf8(content2).unwrap()
            ),
        ];
        let mut out = Vec::from(&b"%PDF-1.4\n"[..]);
        let mut offsets = vec![0usize];
        for obj in &objs {
            offsets.push(out.len());
            out.extend_from_slice(obj.as_bytes());
        }
        let xref_pos = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for &off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[tokio::test]
    async fn container_pdf_opens_playlist_and_navigates_dual_and_vertical_modes() {
        let dir = std::env::temp_dir().join(format!("viewer-pdf-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("comic.pdf");
        std::fs::write(&pdf_path, build_minimal_pdf_two_pages()).unwrap();

        let frames = SharedFrameStore::new();
        let handle = CoreRuntime::spawn(ViewerCore::new(
            DecodeLimits::default(),
            frames.clone(),
            None,
        ));
        let mut events = handle.subscribe_events();

        let _ = handle
            .dispatch(Envelope::new(
                "open-pdf",
                ClientKind::Cli,
                ViewerCommand::Open {
                    path: pdf_path.to_string_lossy().into_owned(),
                },
            ))
            .await
            .unwrap();

        loop {
            match events.recv().await.unwrap() {
                ViewerEvent::ContentReady { .. } => break,
                ViewerEvent::ContentFailed { error, .. } => {
                    panic!("PDF decode failed unexpectedly: {error:?}");
                }
                _ => {}
            }
        }
        let st = handle.latest_snapshot();
        assert_eq!(st.playlist.len(), 2);
        assert_eq!(st.current_index, Some(0));
        assert!(!st.scan_in_progress);
        assert!(
            st.current_path
                .as_deref()
                .unwrap()
                .starts_with("photon-pdf://")
        );

        // Switch to Dual & Vertical modes and verify navigation steps cleanly.
        let _ = handle
            .dispatch(Envelope::new(
                "set-dual",
                ClientKind::Gui,
                ViewerCommand::SetViewMode {
                    mode: ViewerViewMode::Dual,
                },
            ))
            .await
            .unwrap();
        assert_eq!(handle.latest_snapshot().view_mode, ViewerViewMode::Dual);

        let _ = handle
            .dispatch(Envelope::new(
                "next-page",
                ClientKind::Gui,
                ViewerCommand::Next,
            ))
            .await
            .unwrap();
        loop {
            if let ViewerEvent::ContentReady { .. } = events.recv().await.unwrap() {
                break;
            }
        }
        assert_eq!(handle.latest_snapshot().current_index, Some(1));

        let _ = handle
            .dispatch(Envelope::new(
                "set-manhwa",
                ClientKind::Gui,
                ViewerCommand::SetViewMode {
                    mode: ViewerViewMode::Vertical,
                },
            ))
            .await
            .unwrap();
        assert_eq!(handle.latest_snapshot().view_mode, ViewerViewMode::Vertical);

        handle.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
