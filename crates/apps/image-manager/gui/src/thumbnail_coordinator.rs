//! Asynchronous Manager Thumbnail Coordinator with:
//! - Persistent bounded [`comp_image::ThumbnailDiskCache`] + byte-weighted RAM LRU cache
//! - Visible-range priority scheduling (`visible_start..visible_end` processed first)
//! - Epoch-based cooperative cancellation when changing folders or scrolling rapidly
//! - Negative error cache (15s TTL) preventing repeated thrashing on corrupt files.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub use comp_image::ThumbKey;
use comp_image::{
    DecodeLimits, DecodedThumbnail, NegativeThumbCache, ThumbnailDiskCache, ThumbnailRamCache,
    decode_thumbnail, quantize_thumbnail_bucket,
};
use manager_protocol::ThumbDiagnostics;
use tokio::sync::mpsc;

const MAX_QUEUED_REQUESTS: usize = 96;
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_NEGATIVE_ENTRIES: usize = 1024;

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

pub struct ManagerThumbnailCoordinator {
    rt_handle: tokio::runtime::Handle,
    disk_cache: Arc<ThumbnailDiskCache>,
    limits: DecodeLimits,
    max_workers: usize,
    ram_lru: ThumbnailRamCache,
    negative_cache: NegativeThumbCache<()>,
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
            ram_lru: ThumbnailRamCache::new(ram_budget_bytes, 2 * 1024 * 1024),
            negative_cache: NegativeThumbCache::new(NEGATIVE_CACHE_TTL, MAX_NEGATIVE_ENTRIES),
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
        self.ram_lru.invalidate_path(path);
        self.negative_cache.invalidate_path(path);
    }

    pub fn poll_completions(&mut self) -> bool {
        let mut updated = false;
        while let Ok(done) = self.rx.try_recv() {
            self.in_flight.remove(&done.key);
            if let Some(thumb) = done.thumb {
                self.ram_lru.insert(done.key, thumb, done.disk_hit);
                updated = true;
            } else if done.listing_epoch == self.current_epoch {
                self.negative_cache.insert(
                    ThumbKey {
                        path: done.key.path,
                        bucket_px: 0,
                    },
                    (),
                );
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
        self.negative_cache.purge_expired();

        let mut new_jobs = Vec::new();
        for item in demanded {
            let key = ThumbKey {
                path: item.path.clone(),
                bucket_px: quantize_thumbnail_bucket(item.requested_px),
            };
            let neg_key = ThumbKey {
                path: item.path.clone(),
                bucket_px: 0,
            };
            if self.ram_lru.peek(&key).is_some()
                || self.in_flight.contains(&key)
                || self.negative_cache.is_fresh(&neg_key)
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
            ram_cache_entries: self.ram_lru.entry_count(),
            ram_cache_bytes: self.ram_lru.used_bytes(),
            gpu_cache_entries: gpu_entries,
            gpu_cache_bytes: gpu_bytes,
            queued_requests: self.queue.len(),
            active_workers: self.in_flight.len(),
            cache_hits: self.ram_lru.hits(),
            disk_cache_hits: self.ram_lru.disk_hits(),
            cache_misses: self.ram_lru.misses(),
            last_frame_uploads: last_uploads,
        }
    }
}
