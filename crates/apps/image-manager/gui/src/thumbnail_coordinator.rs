//! Asynchronous Manager Thumbnail Coordinator with:
//! - Persistent bounded [`comp_image::ThumbnailDiskCache`] + byte-weighted RAM LRU cache
//! - Visible-range priority scheduling (`visible_start..visible_end` processed first)
//! - Epoch-based cooperative cancellation when changing folders or scrolling rapidly
//! - Negative error cache (15s TTL) preventing repeated thrashing on corrupt files.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use comp_image::{
    DecodeLimits, DecodedThumbnail, ThumbnailDiskCache, decode_thumbnail, quantize_thumbnail_bucket,
};
use manager_protocol::ThumbDiagnostics;
use tokio::sync::mpsc;

const MAX_QUEUED_REQUESTS: usize = 96;
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub path: PathBuf,
    pub bucket_px: u32,
}

#[derive(Debug, Clone)]
pub struct DemandedThumb {
    pub path: PathBuf,
    pub file_bytes: u64,
    pub modified_ms: u64,
    pub priority: usize,
    /// Physical-pixel edge requested by the calling view. Quantized to a cache bucket
    /// when scheduling so decode/RAM/GPU keys always match what the view looks up.
    pub requested_px: u32,
}

struct QueuedJob {
    key: ThumbKey,
    file_bytes: u64,
    modified_ms: u64,
    listing_epoch: u64,
    priority: usize,
}

struct CompletedJob {
    key: ThumbKey,
    listing_epoch: u64,
    disk_hit: bool,
    thumb: Option<DecodedThumbnail>,
}

struct RamLru {
    budget_bytes: usize,
    used_bytes: usize,
    order: VecDeque<ThumbKey>,
    entries: HashMap<ThumbKey, DecodedThumbnail>,
    hits: u64,
    disk_hits: u64,
    misses: u64,
}

impl RamLru {
    fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes: budget_bytes.max(2 * 1024 * 1024),
            used_bytes: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
            hits: 0,
            disk_hits: 0,
            misses: 0,
        }
    }

    fn peek(&self, key: &ThumbKey) -> Option<&DecodedThumbnail> {
        self.entries.get(key)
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

    fn insert(&mut self, key: ThumbKey, thumb: DecodedThumbnail) {
        let b = thumb.byte_len();
        if b == 0 || b > self.budget_bytes {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.byte_len());
            self.order.retain(|k| k != &key);
        }
        while self.used_bytes + b > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(ev) = self.entries.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(ev.byte_len());
            }
        }
        self.used_bytes += b;
        self.order.push_back(key.clone());
        self.entries.insert(key, thumb);
    }

    fn set_budget(&mut self, budget_bytes: usize) {
        self.budget_bytes = budget_bytes.max(2 * 1024 * 1024);
        while self.used_bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(ev) = self.entries.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(ev.byte_len());
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used_bytes = 0;
    }

    fn touch(&mut self, key: &ThumbKey) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }
}

pub struct ManagerThumbnailCoordinator {
    rt_handle: tokio::runtime::Handle,
    disk_cache: Arc<ThumbnailDiskCache>,
    limits: DecodeLimits,
    max_workers: usize,
    ram_lru: RamLru,
    negative_cache: HashMap<PathBuf, Instant>,
    in_flight: HashSet<ThumbKey>,
    queue: VecDeque<QueuedJob>,
    current_epoch: u64,
    tx: mpsc::UnboundedSender<CompletedJob>,
    rx: mpsc::UnboundedReceiver<CompletedJob>,
    repaint_ctx: Option<egui::Context>,
}

impl ManagerThumbnailCoordinator {
    pub fn new(
        rt_handle: tokio::runtime::Handle,
        disk_cache: ThumbnailDiskCache,
        ram_budget_bytes: usize,
        max_workers: usize,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            rt_handle,
            disk_cache: Arc::new(disk_cache),
            limits: DecodeLimits::default(),
            max_workers: max_workers.clamp(1, 8),
            ram_lru: RamLru::new(ram_budget_bytes),
            negative_cache: HashMap::new(),
            in_flight: HashSet::new(),
            queue: VecDeque::new(),
            current_epoch: 0,
            tx,
            rx,
            repaint_ctx: None,
        }
    }

    pub fn set_repaint_ctx(&mut self, ctx: egui::Context) {
        self.repaint_ctx = Some(ctx);
    }

    pub fn update_budgets(&mut self, ram_budget_bytes: usize, max_workers: usize) {
        self.ram_lru.set_budget(ram_budget_bytes);
        self.max_workers = max_workers.clamp(1, 8);
    }

    pub fn invalidate_epoch(&mut self, listing_epoch: u64) {
        if self.current_epoch != listing_epoch {
            self.current_epoch = listing_epoch;
            self.queue.clear();
        }
    }

    pub fn clear_memory(&mut self) {
        self.ram_lru.clear();
        self.negative_cache.clear();
        self.queue.clear();
    }

    /// Drop queued thumbnail jobs that have not started yet. In-flight blocking decodes
    /// finish cooperatively and their results stay in the bounded RAM cache.
    pub fn clear_queue(&mut self) {
        self.queue.clear();
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        let keys: Vec<ThumbKey> = self
            .ram_lru
            .entries
            .keys()
            .filter(|k| k.path == path)
            .cloned()
            .collect();
        for k in keys {
            if let Some(old) = self.ram_lru.entries.remove(&k) {
                self.ram_lru.used_bytes = self.ram_lru.used_bytes.saturating_sub(old.byte_len());
            }
            self.ram_lru.order.retain(|x| x != &k);
        }
        self.negative_cache.remove(path);
    }

    pub fn poll_completions(&mut self) -> bool {
        let mut updated = false;
        while let Ok(done) = self.rx.try_recv() {
            self.in_flight.remove(&done.key);
            if done.disk_hit {
                self.ram_lru.disk_hits += 1;
            }
            if let Some(thumb) = done.thumb {
                self.ram_lru.insert(done.key, thumb);
                updated = true;
            } else if done.listing_epoch == self.current_epoch {
                self.negative_cache
                    .insert(done.key.path, Instant::now() + NEGATIVE_CACHE_TTL);
            }
        }
        self.pump_queue();
        updated
    }

    pub fn get_ram(&mut self, path: &Path, bucket_px: u32) -> Option<&DecodedThumbnail> {
        let key = ThumbKey {
            path: path.to_path_buf(),
            bucket_px: quantize_thumbnail_bucket(bucket_px),
        };
        self.ram_lru.get(&key)
    }

    pub fn schedule_demanded(&mut self, demanded: &[DemandedThumb], listing_epoch: u64) {
        self.invalidate_epoch(listing_epoch);
        let now = Instant::now();
        self.negative_cache.retain(|_, exp| *exp > now);

        let mut new_jobs = Vec::new();
        for item in demanded {
            let key = ThumbKey {
                path: item.path.clone(),
                bucket_px: quantize_thumbnail_bucket(item.requested_px),
            };
            if self.ram_lru.peek(&key).is_some()
                || self.in_flight.contains(&key)
                || self.negative_cache.contains_key(&item.path)
            {
                continue;
            }
            if self.queue.iter().any(|j| j.key == key) {
                continue;
            }
            new_jobs.push(QueuedJob {
                key,
                file_bytes: item.file_bytes,
                modified_ms: item.modified_ms,
                listing_epoch,
                priority: item.priority,
            });
        }
        new_jobs.sort_by_key(|j| j.priority);
        for job in new_jobs {
            if self.queue.len() >= MAX_QUEUED_REQUESTS {
                break;
            }
            self.queue.push_back(job);
        }
        self.pump_queue();
    }

    fn pump_queue(&mut self) {
        while self.in_flight.len() < self.max_workers {
            let Some(job) = self.queue.pop_front() else {
                break;
            };
            if job.listing_epoch != self.current_epoch {
                continue;
            }
            let key = job.key.clone();
            if !self.in_flight.insert(key.clone()) {
                continue;
            }
            let disk = self.disk_cache.clone();
            let limits = self.limits;
            let tx = self.tx.clone();
            let repaint = self.repaint_ctx.clone();
            self.rt_handle.spawn_blocking(move || {
                let mut disk_hit = false;
                let thumb = if job.file_bytes > 0
                    && let Some(cached) = disk.load(
                        &job.key.path,
                        job.file_bytes,
                        job.modified_ms,
                        job.key.bucket_px,
                    ) {
                    disk_hit = true;
                    Some(cached)
                } else {
                    match decode_thumbnail(&job.key.path, job.key.bucket_px, &limits, true) {
                        Ok(decoded) => {
                            if job.modified_ms > 0 {
                                let _ = disk.store(&job.key.path, job.modified_ms, &decoded);
                            }
                            Some(decoded)
                        }
                        Err(_) => None,
                    }
                };

                let _ = tx.send(CompletedJob {
                    key: job.key,
                    listing_epoch: job.listing_epoch,
                    disk_hit,
                    thumb,
                });
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            });
        }
    }

    pub fn diagnostics(
        &self,
        gpu_entries: usize,
        gpu_bytes: usize,
        last_uploads: usize,
    ) -> ThumbDiagnostics {
        ThumbDiagnostics {
            ram_cache_entries: self.ram_lru.entries.len(),
            ram_cache_bytes: self.ram_lru.used_bytes,
            gpu_cache_entries: gpu_entries,
            gpu_cache_bytes: gpu_bytes,
            queued_requests: self.queue.len(),
            active_workers: self.in_flight.len(),
            cache_hits: self.ram_lru.hits,
            disk_cache_hits: self.ram_lru.disk_hits,
            cache_misses: self.ram_lru.misses,
            last_frame_uploads: last_uploads,
        }
    }
}
