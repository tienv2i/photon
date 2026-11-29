//! Authoritative `ViewerCore` domain state machine, zero-wait single-file open,
//! cooperative background `name-first` sibling scan, adaptive `VolumeIoGate`, and
//! bounded directional prefetch.
//!
//! Shared identically by both `viewer-headless` and `viewer-gui` (`0%` GUI dependencies).

pub mod io_admission;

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
use fw_protocol::{CommandResponse, ERR_INVALID_REQUEST, ERR_UNSUPPORTED, Envelope, ProtocolError};
use fw_runtime::{AppCore, RuntimeContext};
use io_admission::{BackgroundWorkKind, VolumeIoGate};
use tokio::sync::{Notify, watch};
use viewer_protocol::{
    FilmstripDiagnostics, ImageSummary, LoadStatus, ViewerCommand, ViewerConfig, ViewerEvent,
    ViewerQuery, ViewerState, ViewerViewMode, ViewportDiagnostics, dual_spread_slots,
    protocol_schemas, step_dual_spread_index,
};

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 64.0;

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
        }
    }
}

struct PendingDecodeJob {
    job_id: u64,
    item_id: u64,
    path: PathBuf,
    display_path: String,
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
}

impl Drop for ViewerCore {
    fn drop(&mut self) {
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
                self.state.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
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
                self.state.zoom = (self.state.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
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

        // 1. Always launch Foreground main-image decode FIRST so it claims the reserved
        //    VolumeIoGate foreground slot BEFORE any background directory scan task runs!
        if let Some(job) = self.pending_decode.take() {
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
            } else {
                let sender = ctx.custom_sender();
                let gate = self.io_gate.clone();
                let latest = self.latest_job_id.clone();
                let budget = self.decode_budget();
                let auto_orient = self.config.decode.auto_orient_exif;

                tokio::spawn(async move {
                    let vol = gate.resolve_volume(&job.path);
                    let Some(_fg_permit) = gate.acquire_foreground_for_volume(vol.volume_id).await
                    else {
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
        }

        // 2. Launch cooperative background sibling directory scan (automatically deferred on
        //    Conservative HDD/FUSE volumes by VolumeIoGate until Foreground read finishes!).
        if let Some(scan_job) = self.pending_scan.take() {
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
                    tokio::task::spawn_blocking(move || scanner.scan_siblings(&dir, &cancel_tok))
                        .await;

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
        }
    }
}

impl ViewerCore {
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
