//! App-local asynchronous Thumbnail Coordinator with:
//! - Lazy activation (zero worker tasks, zero reads when Filmstrip is OFF)
//! - Visibility & collection epochs + instant cooperative cancellation
//! - Request deduplication, visible-first priority, and bounded queue (`<= 64`)
//! - Byte-weighted RAM LRU cache (`default 32 MiB`) + Negative error cache (`15s` TTL)
//! - Per-volume `VolumeIoGate` integration so thumbnails yield to Foreground main image reads.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use comp_image::{
    DecodeLimits, DecodedThumbnail, ImageCodecError, decode_thumbnail, quantize_thumbnail_bucket,
};
use tokio::sync::mpsc;
use viewer_core::io_admission::{BackgroundWorkKind, VolumeIoGate};

pub const MAX_QUEUED_THUMB_REQUESTS: usize = 64;
pub const MAX_CONCURRENT_THUMB_WORKERS: usize = 2;
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_NEGATIVE_ENTRIES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub path: PathBuf,
    pub bucket_px: u32,
}

#[derive(Debug, Clone, Copy)]
pub enum ThumbTileState<'a> {
    Ready(&'a DecodedThumbnail),
    Loading,
    Error(&'a str),
}

#[derive(Debug, Clone)]
pub struct DemandedTile {
    pub path: PathBuf,
    pub is_visible: bool,
    pub distance_from_focus: usize,
}

#[derive(Debug, Clone)]
struct QueuedThumbJob {
    key: ThumbKey,
    collection_epoch: u64,
    visibility_epoch: u64,
    is_visible: bool,
    distance_from_focus: usize,
}

struct CompletedThumbJob {
    key: ThumbKey,
    collection_epoch: u64,
    visibility_epoch: u64,
    elapsed_ms: f64,
    result: Result<DecodedThumbnail, ImageCodecError>,
}

pub type ThumbDecodeFn = Arc<
    dyn Fn(&Path, u32, &DecodeLimits, bool) -> Result<DecodedThumbnail, ImageCodecError>
        + Send
        + Sync,
>;

struct ByteWeightedRamLru {
    budget_bytes: usize,
    used_bytes: usize,
    order: VecDeque<ThumbKey>,
    entries: HashMap<ThumbKey, DecodedThumbnail>,
    hits: u64,
    misses: u64,
}

impl ByteWeightedRamLru {
    fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes: budget_bytes.max(256 * 1024),
            used_bytes: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    fn get(&mut self, key: &ThumbKey) -> Option<&DecodedThumbnail> {
        if self.entries.contains_key(key) {
            self.hits += 1;
            self.touch(key);
            self.entries.get(key)
        } else {
            self.misses += 1;
            None
        }
    }

    fn peek(&self, key: &ThumbKey) -> Option<&DecodedThumbnail> {
        self.entries.get(key)
    }

    fn contains(&self, key: &ThumbKey) -> bool {
        self.entries.contains_key(key)
    }

    fn insert(&mut self, key: ThumbKey, thumb: DecodedThumbnail) {
        let bytes = thumb.byte_len();
        if bytes > self.budget_bytes {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.byte_len());
            self.order.retain(|k| k != &key);
        }
        while self.used_bytes + bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(removed.byte_len());
            }
        }
        self.used_bytes += bytes;
        self.order.push_back(key.clone());
        self.entries.insert(key, thumb);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used_bytes = 0;
    }

    fn touch(&mut self, key: &ThumbKey) {
        if self.order.back() == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}

pub struct ThumbnailCoordinator {
    rt_handle: tokio::runtime::Handle,
    io_gate: Arc<VolumeIoGate>,
    limits: DecodeLimits,
    auto_orient: bool,
    decode_fn: ThumbDecodeFn,
    wake_gui: Arc<dyn Fn() + Send + Sync>,
    result_tx: mpsc::Sender<CompletedThumbJob>,
    result_rx: mpsc::Receiver<CompletedThumbJob>,
    ram_cache: ByteWeightedRamLru,
    negative_cache: HashMap<ThumbKey, (String, Instant)>,
    queue: Vec<QueuedThumbJob>,
    inflight: HashSet<ThumbKey>,
    active_cancel: Arc<AtomicBool>,
    visible: bool,
    visibility_epoch: u64,
    collection_epoch: u64,
    target_bucket_px: u32,
    demanded_count: usize,
    error_count: u64,
    stale_or_cancelled_count: u64,
    last_decode_ms: f64,
}

impl ThumbnailCoordinator {
    pub fn new(
        rt_handle: tokio::runtime::Handle,
        io_gate: Arc<VolumeIoGate>,
        limits: DecodeLimits,
        auto_orient: bool,
        ram_budget_bytes: usize,
        wake_gui: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::with_decoder(
            rt_handle,
            io_gate,
            limits,
            auto_orient,
            ram_budget_bytes,
            wake_gui,
            Arc::new(decode_thumbnail),
        )
    }

    pub fn with_decoder(
        rt_handle: tokio::runtime::Handle,
        io_gate: Arc<VolumeIoGate>,
        limits: DecodeLimits,
        auto_orient: bool,
        ram_budget_bytes: usize,
        wake_gui: Arc<dyn Fn() + Send + Sync>,
        decode_fn: ThumbDecodeFn,
    ) -> Self {
        let (result_tx, result_rx) = mpsc::channel(128);
        Self {
            rt_handle,
            io_gate,
            limits,
            auto_orient,
            decode_fn,
            wake_gui,
            result_tx,
            result_rx,
            ram_cache: ByteWeightedRamLru::new(ram_budget_bytes),
            negative_cache: HashMap::new(),
            queue: Vec::new(),
            inflight: HashSet::new(),
            active_cancel: Arc::new(AtomicBool::new(false)),
            visible: false,
            visibility_epoch: 0,
            collection_epoch: 0,
            target_bucket_px: 128,
            demanded_count: 0,
            error_count: 0,
            stale_or_cancelled_count: 0,
            last_decode_ms: 0.0,
        }
    }

    #[cfg(test)]
    pub fn visibility_epoch(&self) -> u64 {
        self.visibility_epoch
    }

    /// Idempotently set Filmstrip visibility. Turning OFF cancels pending thumbnail work immediately.
    pub fn set_visible(&mut self, visible: bool) -> bool {
        if self.visible == visible {
            return false;
        }
        self.visible = visible;
        self.visibility_epoch += 1;
        if !visible {
            self.stale_or_cancelled_count += self.queue.len() as u64;
            self.queue.clear();
            self.demanded_count = 0;
            self.active_cancel.store(true, Ordering::Relaxed);
            self.active_cancel = Arc::new(AtomicBool::new(false));
        }
        true
    }

    /// Stop all pending intake and signal cooperative cancellation for shutdown.
    pub fn shutdown(&mut self) {
        self.visible = false;
        self.visibility_epoch += 1;
        self.queue.clear();
        self.active_cancel.store(true, Ordering::Relaxed);
    }

    /// Drain finished worker results into the RAM / Negative caches and dispatch next queued jobs.
    pub fn poll_results(&mut self) -> Vec<(ThumbKey, DecodedThumbnail)> {
        let now = Instant::now();
        let mut newly_ready = Vec::new();

        while let Ok(done) = self.result_rx.try_recv() {
            self.inflight.remove(&done.key);
            if done.collection_epoch != self.collection_epoch {
                self.stale_or_cancelled_count += 1;
                continue;
            }
            if done.visibility_epoch != self.visibility_epoch || !self.visible {
                self.stale_or_cancelled_count += 1;
                // Keep valid decoded thumbnail in bounded RAM cache so re-enabling the strip is instant,
                // without doing any GPU work while hidden.
                if let Ok(thumb) = done.result {
                    self.ram_cache.insert(done.key, thumb);
                }
                continue;
            }

            match done.result {
                Ok(thumb) => {
                    self.last_decode_ms = done.elapsed_ms;
                    self.negative_cache.remove(&done.key);
                    self.ram_cache.insert(done.key.clone(), thumb.clone());
                    newly_ready.push((done.key, thumb));
                }
                Err(err) => {
                    if err.code() == "io_error" && err.to_string().contains("cancelled") {
                        self.stale_or_cancelled_count += 1;
                    } else {
                        self.error_count += 1;
                        if self.negative_cache.len() >= MAX_NEGATIVE_ENTRIES {
                            self.negative_cache.retain(|_, (_, exp)| *exp > now);
                        }
                        self.negative_cache
                            .insert(done.key, (err.code().to_owned(), now + NEGATIVE_CACHE_TTL));
                    }
                }
            }
        }

        if self.visible {
            self.pump_workers();
        }
        newly_ready
    }

    /// Synchronize demanded `[visible + overscan]` tiles for the current frame.
    pub fn sync_demanded(
        &mut self,
        collection_epoch: u64,
        requested_px: u32,
        demanded: &[DemandedTile],
        main_image_loading: bool,
    ) {
        if !self.visible {
            return;
        }

        let bucket_px = quantize_thumbnail_bucket(requested_px);
        if collection_epoch != self.collection_epoch {
            self.collection_epoch = collection_epoch;
            self.stale_or_cancelled_count += self.queue.len() as u64;
            self.queue.clear();
            self.active_cancel.store(true, Ordering::Relaxed);
            self.active_cancel = Arc::new(AtomicBool::new(false));
        }
        self.target_bucket_px = bucket_px;
        self.demanded_count = demanded.len();

        let now = Instant::now();
        let wanted_map: HashMap<ThumbKey, &DemandedTile> = demanded
            .iter()
            .map(|d| {
                (
                    ThumbKey {
                        path: d.path.clone(),
                        bucket_px,
                    },
                    d,
                )
            })
            .collect();

        // Drop queued requests that scrolled out of the visible + overscan window
        let before_len = self.queue.len();
        self.queue.retain(|job| wanted_map.contains_key(&job.key));
        self.stale_or_cancelled_count += before_len.saturating_sub(self.queue.len()) as u64;

        // Refresh priority on remaining queued items and enqueue missing ones
        let mut queued_keys: HashSet<ThumbKey> = self.queue.iter().map(|j| j.key.clone()).collect();
        for job in &mut self.queue {
            if let Some(d) = wanted_map.get(&job.key) {
                job.is_visible = d.is_visible;
                job.distance_from_focus = d.distance_from_focus;
            }
        }

        for (key, d) in wanted_map {
            if self.ram_cache.contains(&key) {
                let _ = self.ram_cache.get(&key);
                continue;
            }
            if let Some((_, exp)) = self.negative_cache.get(&key) {
                if *exp > now {
                    continue;
                }
                self.negative_cache.remove(&key);
            }
            if self.inflight.contains(&key) || queued_keys.contains(&key) {
                continue;
            }
            let _ = self.ram_cache.get(&key); // records cache miss once on enqueue
            queued_keys.insert(key.clone());
            self.queue.push(QueuedThumbJob {
                key,
                collection_epoch: self.collection_epoch,
                visibility_epoch: self.visibility_epoch,
                is_visible: d.is_visible,
                distance_from_focus: d.distance_from_focus,
            });
        }

        // Sort so highest priority (visible & closest to focus) sits at the END for O(1) pop()!
        self.queue.sort_by(|a, b| {
            a.is_visible
                .cmp(&b.is_visible)
                .then_with(|| b.distance_from_focus.cmp(&a.distance_from_focus))
        });

        // Enforce strict queue cap (`<= 64`), dropping lowest-priority overscan items at the front
        if self.queue.len() > MAX_QUEUED_THUMB_REQUESTS {
            let excess = self.queue.len() - MAX_QUEUED_THUMB_REQUESTS;
            self.queue.drain(0..excess);
            self.stale_or_cancelled_count += excess as u64;
        }

        // Prioritize foreground main image first before launching new background workers
        if !main_image_loading {
            self.pump_workers();
        }
    }

    pub fn tile_state(&self, path: &Path, bucket_px: u32) -> ThumbTileState<'_> {
        let key = ThumbKey {
            path: path.to_path_buf(),
            bucket_px,
        };
        if let Some(thumb) = self.ram_cache.peek(&key) {
            return ThumbTileState::Ready(thumb);
        }
        if let Some((code, exp)) = self.negative_cache.get(&key)
            && *exp > Instant::now()
        {
            return ThumbTileState::Error(code.as_str());
        }
        ThumbTileState::Loading
    }

    /// Returns `true` when all visible tiles in `visible_paths` have settled (`Ready` or `Error`).
    pub fn are_visible_tiles_settled(&self, visible_paths: &[PathBuf]) -> bool {
        if !self.visible {
            return true;
        }
        let now = Instant::now();
        visible_paths.iter().all(|p| {
            let key = ThumbKey {
                path: p.clone(),
                bucket_px: self.target_bucket_px,
            };
            self.ram_cache.contains(&key)
                || self
                    .negative_cache
                    .get(&key)
                    .is_some_and(|(_, exp)| *exp > now)
        })
    }

    pub fn clear_ram_cache(&mut self) {
        self.ram_cache.clear();
        self.negative_cache.clear();
    }

    pub fn stats_snapshot(&self) -> CoordinatorStats {
        let mut queued_visible = 0usize;
        let mut queued_overscan = 0usize;
        for j in &self.queue {
            if j.is_visible {
                queued_visible += 1;
            } else {
                queued_overscan += 1;
            }
        }
        CoordinatorStats {
            visible: self.visible,
            visibility_epoch: self.visibility_epoch,
            target_bucket_px: self.target_bucket_px,
            demanded_count: self.demanded_count,
            queued_visible,
            queued_overscan,
            inflight_workers: self.inflight.len(),
            ram_cache_entries: self.ram_cache.entries.len(),
            ram_cache_bytes: self.ram_cache.used_bytes,
            ram_cache_budget_bytes: self.ram_cache.budget_bytes,
            ram_cache_hits: self.ram_cache.hits,
            ram_cache_misses: self.ram_cache.misses,
            negative_cache_entries: self.negative_cache.len(),
            error_count: self.error_count,
            stale_or_cancelled_count: self.stale_or_cancelled_count,
            last_decode_ms: (self.last_decode_ms * 100.0).round() / 100.0,
        }
    }

    fn pump_workers(&mut self) {
        while self.inflight.len() < MAX_CONCURRENT_THUMB_WORKERS {
            let Some(job) = self.queue.pop() else {
                break;
            };
            self.inflight.insert(job.key.clone());

            let gate = self.io_gate.clone();
            let cancel = self.active_cancel.clone();
            let limits = self.limits;
            let auto_orient = self.auto_orient;
            let decode_fn = self.decode_fn.clone();
            let tx = self.result_tx.clone();
            let wake = self.wake_gui.clone();

            self.rt_handle.spawn(async move {
                let Some(_permit) = gate
                    .acquire_background(&job.key.path, BackgroundWorkKind::Thumbnail, &cancel)
                    .await
                else {
                    let _ = tx
                        .send(CompletedThumbJob {
                            key: job.key,
                            collection_epoch: job.collection_epoch,
                            visibility_epoch: job.visibility_epoch,
                            elapsed_ms: 0.0,
                            result: Err(ImageCodecError::Io {
                                path: String::new(),
                                reason: "cancelled".to_owned(),
                            }),
                        })
                        .await;
                    return;
                };

                if cancel.load(Ordering::Relaxed) {
                    let _ = tx
                        .send(CompletedThumbJob {
                            key: job.key,
                            collection_epoch: job.collection_epoch,
                            visibility_epoch: job.visibility_epoch,
                            elapsed_ms: 0.0,
                            result: Err(ImageCodecError::Io {
                                path: String::new(),
                                reason: "cancelled".to_owned(),
                            }),
                        })
                        .await;
                    return;
                }

                let t0 = Instant::now();
                let path = job.key.path.clone();
                let bucket = job.key.bucket_px;
                let res = tokio::task::spawn_blocking(move || {
                    decode_fn(&path, bucket, &limits, auto_orient)
                })
                .await
                .unwrap_or_else(|e| {
                    Err(ImageCodecError::CorruptImage(format!(
                        "thumbnail worker panicked: {e}"
                    )))
                });
                let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

                if tx
                    .send(CompletedThumbJob {
                        key: job.key,
                        collection_epoch: job.collection_epoch,
                        visibility_epoch: job.visibility_epoch,
                        elapsed_ms,
                        result: res,
                    })
                    .await
                    .is_ok()
                {
                    wake();
                }
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoordinatorStats {
    pub visible: bool,
    pub visibility_epoch: u64,
    pub target_bucket_px: u32,
    pub demanded_count: usize,
    pub queued_visible: usize,
    pub queued_overscan: usize,
    pub inflight_workers: usize,
    pub ram_cache_entries: usize,
    pub ram_cache_bytes: usize,
    pub ram_cache_budget_bytes: usize,
    pub ram_cache_hits: u64,
    pub ram_cache_misses: u64,
    pub negative_cache_entries: usize,
    pub error_count: u64,
    pub stale_or_cancelled_count: u64,
    pub last_decode_ms: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use comp_image::ImageFormatKind;
    use std::sync::atomic::AtomicUsize;
    use viewer_protocol::IoPolicyConfig;

    #[tokio::test]
    async fn coordinator_stays_idle_when_hidden_and_caps_queue_and_negative_caches() {
        let decode_calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = decode_calls.clone();
        let fake_decoder: ThumbDecodeFn = Arc::new(move |path, bucket, _limits, _orient| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            if path.to_string_lossy().contains("bad") {
                return Err(ImageCodecError::CorruptImage("broken".to_owned()));
            }
            Ok(DecodedThumbnail {
                width: 32,
                height: 32,
                orig_width: 640,
                orig_height: 480,
                bucket_px: bucket,
                orientation: 1,
                format: ImageFormatKind::Png,
                file_bytes: 512,
                rgba8: Arc::new(vec![128; 32 * 32 * 4]),
            })
        });

        let gate = VolumeIoGate::new(IoPolicyConfig::default());
        let mut coord = ThumbnailCoordinator::with_decoder(
            tokio::runtime::Handle::current(),
            gate,
            DecodeLimits::default(),
            true,
            4 * 1024 * 1024,
            Arc::new(|| {}),
            fake_decoder,
        );

        // 1. Hidden by default -> zero work even if sync_demanded is called!
        let hundred: Vec<DemandedTile> = (0..100)
            .map(|i| DemandedTile {
                path: PathBuf::from(format!("/tmp/fake_{i}.png")),
                is_visible: i < 10,
                distance_from_focus: i,
            })
            .collect();
        coord.sync_demanded(1, 128, &hundred, false);
        assert_eq!(decode_calls.load(Ordering::SeqCst), 0);
        assert_eq!(coord.stats_snapshot().queued_visible, 0);

        // 2. Enable while main_image_loading=true -> queues up to 64 without starting workers yet!
        assert!(coord.set_visible(true));
        coord.sync_demanded(1, 128, &hundred, true);
        let st = coord.stats_snapshot();
        assert_eq!(
            st.queued_visible + st.queued_overscan,
            MAX_QUEUED_THUMB_REQUESTS
        );
        assert_eq!(st.inflight_workers, 0);

        // 3. Toggle OFF clears pending queue immediately and increments visibility_epoch
        assert!(coord.set_visible(false));
        assert_eq!(coord.stats_snapshot().queued_visible, 0);
        assert_eq!(coord.visibility_epoch(), 2);

        // 4. Negative cache prevents repeated decode of corrupt file
        coord.set_visible(true);
        let bad_tile = vec![DemandedTile {
            path: PathBuf::from("/tmp/bad.png"),
            is_visible: true,
            distance_from_focus: 0,
        }];
        coord.sync_demanded(2, 128, &bad_tile, false);
        for _ in 0..20 {
            coord.poll_results();
            if coord.stats_snapshot().negative_cache_entries == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(coord.stats_snapshot().negative_cache_entries, 1);
        let calls_after_first = decode_calls.load(Ordering::SeqCst);
        coord.sync_demanded(2, 128, &bad_tile, false);
        tokio::time::sleep(Duration::from_millis(15)).await;
        coord.poll_results();
        assert_eq!(decode_calls.load(Ordering::SeqCst), calls_after_first);
    }
}
