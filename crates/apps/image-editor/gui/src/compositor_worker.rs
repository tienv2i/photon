//! Dedicated background incremental compositor worker for `photon-image-editor` (`L3`).
//!
//! Responsibilities:
//! - Owns [`CpuCompositeCache`] off the UI thread (zero synchronous compositing on UI thread).
//! - Processes bounded (`<= 32`) deduplicated GPU tile & overview requests in visible-first,
//!   center-out order.
//! - Cancels stale jobs immediately when document/generation/revision changes (`cancelled_jobs`).
//! - Wakes `egui::Context::request_repaint()` ONLY when completed tiles/overview arrive
//!   (guaranteeing 0 idle repaints when the canvas is stationary).

use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread::JoinHandle;

use comp_egui_viewport::{PaddedTileUpload, TileKey, VIEWPORT_TILE_SIZE_PX};
use editor_core::{
    CancelToken, CpuCompositeCache, OverviewSubrectData, SharedDocumentStore, TileCoord,
    build_level_dims, build_padded_gpu_tile_rgba_snapshot, build_padded_gpu_tiles_batch_snapshot,
    composite_overview_rgba_snapshot, composite_overview_subrect_rgba_snapshot,
    compute_overview_size,
};
use editor_protocol::DocumentId;
use egui::{ColorImage, Context};

pub const MAX_PENDING_TILE_JOBS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileJob {
    pub doc_id: DocumentId,
    pub structural_gen: u64,
    pub doc_revision: u64,
    pub lod: u8,
    pub tile_x: u32,
    pub tile_y: u32,
    pub is_visible: bool,
}

#[derive(Debug, Clone)]
pub enum OverviewJobKind {
    Full,
    Subrect([u32; 4]),
}

#[derive(Debug, Clone)]
pub struct OverviewJob {
    pub doc_id: DocumentId,
    pub structural_gen: u64,
    pub doc_revision: u64,
    pub kind: OverviewJobKind,
}

enum InvalidateOp {
    Tiles(DocumentId, Vec<TileCoord>),
    EvictDocument(DocumentId),
    SetBudget(u64),
}

pub enum CompletedCanvasWork {
    Tile {
        doc_id: DocumentId,
        doc_revision: u64,
        key: TileKey,
        upload: PaddedTileUpload,
    },
    /// Atomic batch of all visible GPU tiles for a single `(doc_id, doc_revision, lod)` so the UI
    /// thread swaps every visible tile in the same frame with zero tearing.
    TileBatch {
        doc_id: DocumentId,
        structural_gen: u64,
        doc_revision: u64,
        tiles: Vec<(TileKey, PaddedTileUpload)>,
    },
    OverviewFull {
        doc_id: DocumentId,
        structural_gen: u64,
        doc_revision: u64,
        size: [u32; 2],
        rgba8: Vec<u8>,
    },
    OverviewPartial {
        doc_id: DocumentId,
        structural_gen: u64,
        doc_revision: u64,
        subrect: OverviewSubrectData,
    },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkerTelemetry {
    pub cpu_cache_tiles: usize,
    pub cpu_cache_bytes: u64,
    pub cpu_cache_hits: u64,
    pub cpu_cache_misses: u64,
    pub composite_tiles_computed: u64,
    pub last_composite_ms: f64,
    pub pending_jobs: usize,
    pub cancelled_jobs: u64,
}

struct SharedQueue {
    active_doc_id: Option<DocumentId>,
    active_structural_gen: u64,
    active_doc_revision: u64,
    invalidations: Vec<InvalidateOp>,
    overview_job: Option<OverviewJob>,
    tile_jobs: VecDeque<TileJob>,
    shutdown: bool,
}

pub struct CompositorWorker {
    queue: Arc<(Mutex<SharedQueue>, Condvar)>,
    latest_epoch: Arc<AtomicU64>,
    structural_epoch: Arc<AtomicU64>,
    repaint_ctx: Arc<Mutex<Option<Context>>>,
    telemetry: Arc<Mutex<WorkerTelemetry>>,
    completed_rx: mpsc::Receiver<CompletedCanvasWork>,
    handle: Option<JoinHandle<()>>,
}

impl CompositorWorker {
    pub fn spawn(doc_store: SharedDocumentStore, cpu_cache_budget_bytes: u64) -> Self {
        let queue = Arc::new((
            Mutex::new(SharedQueue {
                active_doc_id: None,
                active_structural_gen: 0,
                active_doc_revision: 0,
                invalidations: Vec::new(),
                overview_job: None,
                tile_jobs: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let latest_epoch = Arc::new(AtomicU64::new(1));
        let structural_epoch = Arc::new(AtomicU64::new(1));
        let repaint_ctx: Arc<Mutex<Option<Context>>> = Arc::new(Mutex::new(None));
        let telemetry = Arc::new(Mutex::new(WorkerTelemetry::default()));
        let (completed_tx, completed_rx) = mpsc::channel();

        let q_bg = queue.clone();
        let epoch_bg = latest_epoch.clone();
        let struct_epoch_bg = structural_epoch.clone();
        let ctx_bg = repaint_ctx.clone();
        let tel_bg = telemetry.clone();

        let handle = std::thread::Builder::new()
            .name("editor-compositor".to_owned())
            .spawn(move || {
                worker_loop(
                    doc_store,
                    cpu_cache_budget_bytes,
                    q_bg,
                    epoch_bg,
                    struct_epoch_bg,
                    ctx_bg,
                    tel_bg,
                    completed_tx,
                );
            })
            .ok();

        Self {
            queue,
            latest_epoch,
            structural_epoch,
            repaint_ctx,
            telemetry,
            completed_rx,
            handle,
        }
    }

    pub fn bind_egui_context(&self, ctx: &Context) {
        if let Ok(mut guard) = self.repaint_ctx.lock()
            && guard.is_none()
        {
            *guard = Some(ctx.clone());
        }
    }

    pub fn set_cpu_cache_budget_bytes(&self, bytes: u64) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.invalidations.push(InvalidateOp::SetBudget(bytes));
            cv.notify_one();
        }
    }

    pub fn evict_document(&self, doc_id: DocumentId) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.invalidations.push(InvalidateOp::EvictDocument(doc_id));
            let before = q.tile_jobs.len();
            q.tile_jobs.retain(|j| j.doc_id != doc_id);
            let dropped = before.saturating_sub(q.tile_jobs.len()) as u64;
            if q.overview_job.as_ref().is_some_and(|j| j.doc_id == doc_id) {
                q.overview_job = None;
            }
            if dropped > 0
                && let Ok(mut tel) = self.telemetry.lock()
            {
                tel.cancelled_jobs += dropped;
                tel.pending_jobs = q.tile_jobs.len() + usize::from(q.overview_job.is_some());
            }
            cv.notify_one();
        }
    }

    /// Update active document / revision tracking; cancels queued jobs belonging to stale documents
    /// or older structural generations.
    pub fn set_active_document(
        &self,
        doc_id: Option<DocumentId>,
        structural_gen: u64,
        doc_revision: u64,
    ) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            let switched = q.active_doc_id != doc_id || q.active_structural_gen != structural_gen;
            q.active_doc_id = doc_id;
            q.active_structural_gen = structural_gen;
            q.active_doc_revision = doc_revision;
            if switched {
                if let Some(id) = doc_id {
                    q.invalidations.push(InvalidateOp::EvictDocument(id));
                }
                self.latest_epoch.fetch_add(1, Ordering::Relaxed);
                self.structural_epoch.fetch_add(1, Ordering::Relaxed);
                let mut dropped = q.tile_jobs.len() as u64;
                q.tile_jobs.clear();
                if q.overview_job.take().is_some() {
                    dropped += 1;
                }
                if dropped > 0
                    && let Ok(mut tel) = self.telemetry.lock()
                {
                    tel.cancelled_jobs += dropped;
                    tel.pending_jobs = 0;
                }
            }
            cv.notify_one();
        }
    }

    /// Invalidate dirty `256×256` CPU composite tiles and drop any queued jobs for older revisions.
    pub fn invalidate_dirty_tiles(
        &self,
        doc_id: DocumentId,
        structural_gen: u64,
        doc_revision: u64,
        dirty_coords: Vec<TileCoord>,
    ) {
        if dirty_coords.is_empty() {
            return;
        }
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.active_doc_id = Some(doc_id);
            q.active_structural_gen = structural_gen;
            q.active_doc_revision = doc_revision;
            q.invalidations
                .push(InvalidateOp::Tiles(doc_id, dirty_coords));
            self.latest_epoch.fetch_add(1, Ordering::Relaxed);
            let before = q.tile_jobs.len();
            q.tile_jobs
                .retain(|j| !(j.doc_id == doc_id && j.doc_revision < doc_revision));
            let mut dropped = before.saturating_sub(q.tile_jobs.len()) as u64;
            if q.overview_job
                .as_ref()
                .is_some_and(|ov| ov.doc_id == doc_id && ov.doc_revision < doc_revision)
            {
                q.overview_job = None;
                dropped += 1;
            }
            if dropped > 0
                && let Ok(mut tel) = self.telemetry.lock()
            {
                tel.cancelled_jobs += dropped;
                tel.pending_jobs = q.tile_jobs.len() + usize::from(q.overview_job.is_some());
            }
            cv.notify_one();
        }
    }

    /// Request a full or sub-rectangle overview update (coalesced with any pending overview job).
    pub fn enqueue_overview(&self, job: OverviewJob) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            let merged = match (&q.overview_job, &job.kind) {
                (Some(prev), OverviewJobKind::Subrect(r_new))
                    if prev.doc_id == job.doc_id && prev.structural_gen == job.structural_gen =>
                {
                    match prev.kind {
                        OverviewJobKind::Full => OverviewJob {
                            kind: OverviewJobKind::Full,
                            ..job
                        },
                        OverviewJobKind::Subrect(r_old) => OverviewJob {
                            kind: OverviewJobKind::Subrect([
                                r_old[0].min(r_new[0]),
                                r_old[1].min(r_new[1]),
                                r_old[2].max(r_new[2]),
                                r_old[3].max(r_new[3]),
                            ]),
                            ..job
                        },
                    }
                }
                _ => job,
            };
            q.overview_job = Some(merged);
            if let Ok(mut tel) = self.telemetry.lock() {
                tel.pending_jobs = q.tile_jobs.len() + 1;
            }
            cv.notify_one();
        }
    }

    /// Enqueue a batch of GPU tile jobs (already ordered visible-first, center-out).
    /// Deduplicates by `(doc_id, structural_gen, lod, tile_x, tile_y)` and enforces `MAX_PENDING_TILE_JOBS`.
    pub fn enqueue_tiles(&self, jobs: &[TileJob]) {
        if jobs.is_empty() {
            return;
        }
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            let mut dropped = 0u64;
            for &job in jobs {
                if let Some(existing) = q.tile_jobs.iter_mut().find(|j| {
                    j.doc_id == job.doc_id
                        && j.structural_gen == job.structural_gen
                        && j.lod == job.lod
                        && j.tile_x == job.tile_x
                        && j.tile_y == job.tile_y
                }) {
                    existing.doc_revision = existing.doc_revision.max(job.doc_revision);
                    existing.is_visible |= job.is_visible;
                    continue;
                }
                if q.tile_jobs.len() >= MAX_PENDING_TILE_JOBS {
                    if job.is_visible {
                        // Drop lowest-priority tail job to make room for visible tile
                        if q.tile_jobs.pop_back().is_some() {
                            dropped += 1;
                        }
                    } else {
                        continue;
                    }
                }
                if job.is_visible {
                    // Keep visible tiles ahead of background prefetch ring tiles
                    if let Some(first_prefetch) = q.tile_jobs.iter().position(|j| !j.is_visible) {
                        q.tile_jobs.insert(first_prefetch, job);
                    } else {
                        q.tile_jobs.push_back(job);
                    }
                } else {
                    q.tile_jobs.push_back(job);
                }
            }
            if let Ok(mut tel) = self.telemetry.lock() {
                tel.cancelled_jobs += dropped;
                tel.pending_jobs = q.tile_jobs.len() + usize::from(q.overview_job.is_some());
            }
            cv.notify_one();
        }
    }

    pub fn try_recv(&self) -> Option<CompletedCanvasWork> {
        self.completed_rx.try_recv().ok()
    }

    pub fn telemetry(&self) -> WorkerTelemetry {
        self.telemetry.lock().map(|t| *t).unwrap_or_default()
    }
}

impl Drop for CompositorWorker {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.shutdown = true;
            cv.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

enum NextWork {
    Overview(OverviewJob),
    VisibleBatch(Vec<TileJob>),
    PrefetchTile(TileJob),
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    doc_store: SharedDocumentStore,
    cpu_cache_budget_bytes: u64,
    queue: Arc<(Mutex<SharedQueue>, Condvar)>,
    latest_epoch: Arc<AtomicU64>,
    structural_epoch: Arc<AtomicU64>,
    repaint_ctx: Arc<Mutex<Option<Context>>>,
    telemetry: Arc<Mutex<WorkerTelemetry>>,
    completed_tx: mpsc::Sender<CompletedCanvasWork>,
) {
    let mut cache = CpuCompositeCache::new(cpu_cache_budget_bytes);

    loop {
        let (next_work, invalidations, pending_after) = {
            let (lock, cv) = &*queue;
            let mut q = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            while !q.shutdown
                && q.invalidations.is_empty()
                && q.overview_job.is_none()
                && q.tile_jobs.is_empty()
            {
                q = match cv.wait(q) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if q.shutdown {
                return;
            }
            let inv = std::mem::take(&mut q.invalidations);
            // Priority order:
            // 1. Initial Full Overview (so a newly opened document appears immediately)
            // 2. Atomic batch of ALL queued Visible TileJobs for the same (doc, gen, lod)
            // 3. Incremental Overview Subrect
            // 4. Background Prefetch TileJob
            let has_visible_tile = q.tile_jobs.front().is_some_and(|j| j.is_visible);
            let ov_is_full = q
                .overview_job
                .as_ref()
                .is_some_and(|ov| matches!(ov.kind, OverviewJobKind::Full));
            let work = if ov_is_full {
                q.overview_job.take().map(NextWork::Overview)
            } else if has_visible_tile {
                let first = q.tile_jobs.pop_front().unwrap();
                let mut batch = vec![first];
                let mut remaining = VecDeque::with_capacity(q.tile_jobs.len());
                while let Some(job) = q.tile_jobs.pop_front() {
                    if job.is_visible
                        && job.doc_id == first.doc_id
                        && job.structural_gen == first.structural_gen
                        && job.lod == first.lod
                    {
                        batch.push(job);
                    } else {
                        remaining.push_back(job);
                    }
                }
                q.tile_jobs = remaining;
                Some(NextWork::VisibleBatch(batch))
            } else if let Some(ov) = q.overview_job.take() {
                Some(NextWork::Overview(ov))
            } else {
                q.tile_jobs.pop_front().map(NextWork::PrefetchTile)
            };
            let pending = q.tile_jobs.len() + usize::from(q.overview_job.is_some());
            (work, inv, pending)
        };

        for op in invalidations {
            match op {
                InvalidateOp::Tiles(doc_id, coords) => {
                    cache.invalidate_tiles(doc_id, &coords);
                }
                InvalidateOp::EvictDocument(doc_id) => {
                    cache.evict_document(doc_id);
                }
                InvalidateOp::SetBudget(bytes) => {
                    cache.set_budget_bytes(bytes);
                }
            }
        }

        let Some(work) = next_work else {
            sync_telemetry(&cache, pending_after, 0, &telemetry);
            continue;
        };

        let start_epoch = latest_epoch.load(Ordering::Relaxed);
        let start_struct_epoch = structural_epoch.load(Ordering::Relaxed);
        let cancel = CancelToken::new(&latest_epoch, start_epoch);
        let struct_cancel = CancelToken::new(&structural_epoch, start_struct_epoch);
        let mut cancelled_inc = 0u64;
        let mut sent_any = false;

        match work {
            NextWork::Overview(job) => {
                // Hold `doc_store.read()` only for `< 0.1 ms` to clone Arc-shared tile maps,
                // then release immediately so the UI thread is never blocked during compositing.
                let snap = doc_store
                    .read()
                    .ok()
                    .and_then(|store| store.get(job.doc_id).map(|d| d.render_snapshot()));
                if let Some(snap) = snap {
                    if snap.structural_generation != job.structural_gen {
                        cancelled_inc += 1;
                    } else {
                        let ov_size = compute_overview_size(snap.canvas_width, snap.canvas_height);
                        let msg =
                            match job.kind {
                                OverviewJobKind::Full => composite_overview_rgba_snapshot(
                                    &snap,
                                    &mut cache,
                                    ov_size,
                                    Some(struct_cancel),
                                )
                                .map(|rgba8| CompletedCanvasWork::OverviewFull {
                                    doc_id: job.doc_id,
                                    structural_gen: job.structural_gen,
                                    doc_revision: snap.doc_revision,
                                    size: ov_size,
                                    rgba8,
                                }),
                                OverviewJobKind::Subrect(rect) => {
                                    composite_overview_subrect_rgba_snapshot(
                                        &snap,
                                        &mut cache,
                                        ov_size,
                                        rect,
                                        Some(struct_cancel),
                                    )
                                    .map(|subrect| {
                                        CompletedCanvasWork::OverviewPartial {
                                            doc_id: job.doc_id,
                                            structural_gen: job.structural_gen,
                                            doc_revision: snap.doc_revision,
                                            subrect,
                                        }
                                    })
                                }
                            };
                        if struct_cancel.is_cancelled() {
                            cancelled_inc += 1;
                        } else if let Some(m) = msg {
                            let _ = completed_tx.send(m);
                            sent_any = true;
                        }
                    }
                }
            }
            NextWork::VisibleBatch(batch) => {
                let first = batch[0];
                let snap = doc_store
                    .read()
                    .ok()
                    .and_then(|store| store.get(first.doc_id).map(|d| d.render_snapshot()));
                if let Some(snap) = snap {
                    if snap.structural_generation != first.structural_gen {
                        cancelled_inc += batch.len() as u64;
                    } else {
                        let level_dims = build_level_dims(snap.canvas_width, snap.canvas_height);
                        let gpu_coords: Vec<(u32, u32)> =
                            batch.iter().map(|j| (j.tile_x, j.tile_y)).collect();
                        // Use `struct_cancel` (not `latest_epoch`) so continuous Move/Opacity drags
                        // never starve or tear: this atomic visible batch completes and swaps all
                        // visible tiles together, then the worker immediately grabs the latest rev!
                        if let Some(built) = build_padded_gpu_tiles_batch_snapshot(
                            &snap,
                            &mut cache,
                            &level_dims,
                            first.lod,
                            &gpu_coords,
                            Some(struct_cancel),
                        ) {
                            if struct_cancel.is_cancelled() {
                                cancelled_inc += batch.len() as u64;
                            } else {
                                let tiles: Vec<(TileKey, PaddedTileUpload)> = built
                                    .into_iter()
                                    .map(|((tx, ty), padded)| {
                                        let color_img = ColorImage::from_rgba_unmultiplied(
                                            [
                                                VIEWPORT_TILE_SIZE_PX as usize,
                                                VIEWPORT_TILE_SIZE_PX as usize,
                                            ],
                                            &padded.rgba8,
                                        );
                                        (
                                            TileKey {
                                                generation: first.structural_gen,
                                                level: first.lod,
                                                tile_x: tx,
                                                tile_y: ty,
                                            },
                                            PaddedTileUpload {
                                                content_width: padded.content_width,
                                                content_height: padded.content_height,
                                                image: color_img,
                                            },
                                        )
                                    })
                                    .collect();
                                if !tiles.is_empty() {
                                    let _ = completed_tx.send(CompletedCanvasWork::TileBatch {
                                        doc_id: first.doc_id,
                                        structural_gen: first.structural_gen,
                                        doc_revision: snap.doc_revision,
                                        tiles,
                                    });
                                    sent_any = true;
                                }
                            }
                        } else if struct_cancel.is_cancelled() {
                            cancelled_inc += batch.len() as u64;
                        }
                    }
                }
            }
            NextWork::PrefetchTile(job) => {
                let snap = doc_store
                    .read()
                    .ok()
                    .and_then(|store| store.get(job.doc_id).map(|d| d.render_snapshot()));
                if let Some(snap) = snap {
                    if snap.structural_generation != job.structural_gen {
                        cancelled_inc += 1;
                    } else {
                        let level_dims = build_level_dims(snap.canvas_width, snap.canvas_height);
                        if let Some(padded) = build_padded_gpu_tile_rgba_snapshot(
                            &snap,
                            &mut cache,
                            &level_dims,
                            job.lod,
                            job.tile_x,
                            job.tile_y,
                            Some(cancel),
                        ) {
                            if cancel.is_cancelled() {
                                cancelled_inc += 1;
                            } else {
                                let color_img = ColorImage::from_rgba_unmultiplied(
                                    [
                                        VIEWPORT_TILE_SIZE_PX as usize,
                                        VIEWPORT_TILE_SIZE_PX as usize,
                                    ],
                                    &padded.rgba8,
                                );
                                let _ = completed_tx.send(CompletedCanvasWork::Tile {
                                    doc_id: job.doc_id,
                                    doc_revision: snap.doc_revision,
                                    key: TileKey {
                                        generation: job.structural_gen,
                                        level: job.lod,
                                        tile_x: job.tile_x,
                                        tile_y: job.tile_y,
                                    },
                                    upload: PaddedTileUpload {
                                        content_width: padded.content_width,
                                        content_height: padded.content_height,
                                        image: color_img,
                                    },
                                });
                                sent_any = true;
                            }
                        } else if cancel.is_cancelled() {
                            cancelled_inc += 1;
                        }
                    }
                }
            }
        }

        sync_telemetry(&cache, pending_after, cancelled_inc, &telemetry);

        if sent_any
            && let Ok(guard) = repaint_ctx.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.request_repaint();
        }
    }
}

fn sync_telemetry(
    cache: &CpuCompositeCache,
    pending_jobs: usize,
    cancelled_inc: u64,
    telemetry: &Arc<Mutex<WorkerTelemetry>>,
) {
    let stats = cache.stats();
    if let Ok(mut tel) = telemetry.lock() {
        tel.cpu_cache_tiles = stats.cached_tiles;
        tel.cpu_cache_bytes = stats.cached_bytes;
        tel.cpu_cache_hits = stats.hits;
        tel.cpu_cache_misses = stats.misses;
        tel.composite_tiles_computed = stats.tiles_computed;
        tel.last_composite_ms = stats.last_composite_ms;
        tel.pending_jobs = pending_jobs;
        tel.cancelled_jobs += cancelled_inc;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use editor_core::{EditorDocument, Layer, new_shared_document_store};
    use editor_protocol::LayerId;

    use super::*;

    #[test]
    fn worker_composites_tile_and_cancels_stale_jobs_on_doc_switch() {
        let store = new_shared_document_store();
        let doc_id = DocumentId(1);
        {
            let mut layer = Layer::new_empty_raster(LayerId(1), "Base".to_owned());
            layer
                .raster_surface_mut()
                .unwrap()
                .fill_rect(0, 0, 64, 64, [255, 80, 40, 255]);
            let doc = EditorDocument::new(
                doc_id,
                "Test".to_owned(),
                None,
                512,
                512,
                vec![layer],
                "New",
                32,
                16 * 1024 * 1024,
            );
            store.write().unwrap().documents.push(doc);
        }

        let worker = CompositorWorker::spawn(store.clone(), 16 * 1024 * 1024);
        worker.set_active_document(Some(doc_id), 1, 1);
        worker.enqueue_tiles(&[TileJob {
            doc_id,
            structural_gen: 1,
            doc_revision: 1,
            lod: 0,
            tile_x: 0,
            tile_y: 0,
            is_visible: true,
        }]);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received_tile = false;
        while Instant::now() < deadline {
            match worker.try_recv() {
                Some(CompletedCanvasWork::Tile { doc_id: d, key, .. }) => {
                    assert_eq!(d, doc_id);
                    assert_eq!(key.tile_x, 0);
                    assert_eq!(key.tile_y, 0);
                    received_tile = true;
                    break;
                }
                Some(CompletedCanvasWork::TileBatch {
                    doc_id: d, tiles, ..
                }) => {
                    assert_eq!(d, doc_id);
                    assert!(tiles.iter().any(|(k, _)| k.tile_x == 0 && k.tile_y == 0));
                    received_tile = true;
                    break;
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(received_tile, "worker should produce completed tile");
        assert!(worker.telemetry().composite_tiles_computed >= 1);

        // Enqueue a batch of jobs and immediately switch active document -> queued jobs cancelled
        let batch: Vec<TileJob> = (0..10)
            .map(|tx| TileJob {
                doc_id,
                structural_gen: 1,
                doc_revision: 1,
                lod: 0,
                tile_x: tx,
                tile_y: 0,
                is_visible: false,
            })
            .collect();
        worker.enqueue_tiles(&batch);
        worker.set_active_document(Some(DocumentId(2)), 1, 1);
        assert!(worker.telemetry().cancelled_jobs >= 1);
    }

    #[test]
    fn worker_cancels_stale_jobs_on_revision_invalidation_and_overview_supersede() {
        let store = new_shared_document_store();
        let doc_id = DocumentId(1);
        {
            let mut layer = Layer::new_empty_raster(LayerId(1), "Base".to_owned());
            layer
                .raster_surface_mut()
                .unwrap()
                .fill_rect(0, 0, 128, 128, [30, 160, 220, 255]);
            let doc = EditorDocument::new(
                doc_id,
                "RevCancel".to_owned(),
                None,
                1024,
                1024,
                vec![layer],
                "New",
                32,
                16 * 1024 * 1024,
            );
            store.write().unwrap().documents.push(doc);
        }

        let worker = CompositorWorker::spawn(store, 16 * 1024 * 1024);
        worker.set_active_document(Some(doc_id), 1, 1);

        // Supersede pending overview job with a newer revision
        worker.enqueue_overview(OverviewJob {
            doc_id,
            structural_gen: 1,
            doc_revision: 1,
            kind: OverviewJobKind::Full,
        });
        worker.enqueue_overview(OverviewJob {
            doc_id,
            structural_gen: 1,
            doc_revision: 2,
            kind: OverviewJobKind::Full,
        });

        // Enqueue stale revision=1 tiles, then invalidate with revision=3
        let stale_tiles: Vec<TileJob> = (0..6)
            .map(|tx| TileJob {
                doc_id,
                structural_gen: 1,
                doc_revision: 1,
                lod: 0,
                tile_x: tx,
                tile_y: 0,
                is_visible: false,
            })
            .collect();
        worker.enqueue_tiles(&stale_tiles);
        worker.invalidate_dirty_tiles(doc_id, 1, 3, vec![TileCoord::new(0, 0)]);

        assert!(
            worker.telemetry().cancelled_jobs >= 2,
            "expected >= 2 stale cancelled jobs, got {}",
            worker.telemetry().cancelled_jobs
        );
    }
}
