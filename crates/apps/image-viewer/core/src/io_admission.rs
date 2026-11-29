//! Adaptive per-volume I/O admission controller (`VolumeIoGate`).
//!
//! Coordinates concurrent storage operations across Foreground main-image reads,
//! background directory scans, directional prefetch, and (when GUI is active)
//! background thumbnail decodes — without introducing any GUI dependencies into `viewer-core`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use comp_dir_scan::{StorageMedium, VolumeProfile, probe_storage_profile};
use tokio::sync::Notify;
use viewer_protocol::{IoDiagnostics, IoModeSetting, IoPolicyConfig};

const SLOW_IO_DEMOTE_MS: f64 = 45.0;
const FAST_IO_RECOVER_MS: f64 = 15.0;
const MIN_HYSTERESIS_SAMPLES: u64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveIoProfile {
    Fast,
    Conservative,
    Manual,
}

impl EffectiveIoProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Conservative => "conservative",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundWorkKind {
    Scan,
    Thumbnail,
    Prefetch,
}

struct VolumeBucket {
    profile: VolumeProfile,
    fg_active: usize,
    fg_waiting: usize,
    bg_active: usize,
    deferred_bg_admissions: u64,
    observed_read_ema_ms: f64,
    observed_samples: u64,
    demoted_slow: bool,
}

impl VolumeBucket {
    fn new(profile: VolumeProfile) -> Self {
        Self {
            profile,
            fg_active: 0,
            fg_waiting: 0,
            bg_active: 0,
            deferred_bg_admissions: 0,
            observed_read_ema_ms: 0.0,
            observed_samples: 0,
            demoted_slow: false,
        }
    }

    fn effective_profile(&self, policy: &IoPolicyConfig) -> EffectiveIoProfile {
        match policy.mode {
            IoModeSetting::Fast => EffectiveIoProfile::Fast,
            IoModeSetting::Conservative => EffectiveIoProfile::Conservative,
            IoModeSetting::Manual => EffectiveIoProfile::Manual,
            IoModeSetting::Auto => {
                if self.profile.medium.prefers_fast_io() && !self.demoted_slow {
                    EffectiveIoProfile::Fast
                } else {
                    EffectiveIoProfile::Conservative
                }
            }
        }
    }

    fn bg_limit(&self, policy: &IoPolicyConfig) -> usize {
        match self.effective_profile(policy) {
            EffectiveIoProfile::Fast => 2,
            EffectiveIoProfile::Conservative => 1,
            EffectiveIoProfile::Manual => usize::from(policy.manual_bg_concurrency.clamp(1, 4)),
        }
    }

    fn prefetch_allowed(&self, policy: &IoPolicyConfig) -> bool {
        if !policy.prefetch_enabled {
            return false;
        }
        match self.effective_profile(policy) {
            EffectiveIoProfile::Fast => true,
            EffectiveIoProfile::Conservative => false,
            EffectiveIoProfile::Manual => policy.manual_bg_concurrency >= 2,
        }
    }
}

struct GateInner {
    policy: IoPolicyConfig,
    volumes: HashMap<u64, VolumeBucket>,
    dir_volume_cache: HashMap<std::path::PathBuf, VolumeProfile>,
    last_volume_id: u64,
    prefetch_hits: u64,
    shutting_down: bool,
}

pub struct VolumeIoGate {
    inner: Mutex<GateInner>,
    notify: Notify,
}

pub struct ForegroundIoPermit {
    gate: Arc<VolumeIoGate>,
    volume_id: u64,
}

impl Drop for ForegroundIoPermit {
    fn drop(&mut self) {
        self.gate.release_foreground(self.volume_id);
    }
}

pub struct BackgroundIoPermit {
    gate: Arc<VolumeIoGate>,
    volume_id: u64,
}

impl Drop for BackgroundIoPermit {
    fn drop(&mut self) {
        self.gate.release_background(self.volume_id);
    }
}

impl VolumeIoGate {
    pub fn new(policy: IoPolicyConfig) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(GateInner {
                policy,
                volumes: HashMap::new(),
                dir_volume_cache: HashMap::new(),
                last_volume_id: 0,
                prefetch_hits: 0,
                shutting_down: false,
            }),
            notify: Notify::new(),
        })
    }

    /// Create a gate with a synthetic `VolumeProfile` pre-seeded for `volume_id = 0`
    /// (used in deterministic unit tests without mocking OS filesystems).
    pub fn with_seeded_profile(policy: IoPolicyConfig, profile: VolumeProfile) -> Arc<Self> {
        let mut volumes = HashMap::new();
        volumes.insert(profile.volume_id, VolumeBucket::new(profile));
        Arc::new(Self {
            inner: Mutex::new(GateInner {
                policy,
                volumes,
                dir_volume_cache: HashMap::new(),
                last_volume_id: profile.volume_id,
                prefetch_hits: 0,
                shutting_down: false,
            }),
            notify: Notify::new(),
        })
    }

    pub fn set_mode(&self, mode: IoModeSetting) {
        if let Ok(mut g) = self.inner.lock() {
            g.policy.mode = mode;
        }
        self.notify.notify_waiters();
    }

    pub fn mark_shutting_down(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.shutting_down = true;
        }
        self.notify.notify_waiters();
    }

    pub fn record_prefetch_hit(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.prefetch_hits += 1;
        }
    }

    pub fn resolve_volume(&self, path: &Path) -> VolumeProfile {
        let container_backing =
            comp_open::VirtualEntryRef::parse(path).map(|v| v.container_path().to_path_buf());
        let backing = container_backing.as_deref().unwrap_or(path);
        let cache_dir_key = backing
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(backing)
            .to_path_buf();
        if let Ok(mut g) = self.inner.lock()
            && let Some(&cached) = g.dir_volume_cache.get(&cache_dir_key)
        {
            g.last_volume_id = cached.volume_id;
            return cached;
        }
        let probed = probe_storage_profile(&cache_dir_key);
        if let Ok(mut g) = self.inner.lock() {
            g.last_volume_id = probed.volume_id;
            if g.dir_volume_cache.len() < 256 {
                g.dir_volume_cache.insert(cache_dir_key, probed);
            }
            g.volumes
                .entry(probed.volume_id)
                .or_insert_with(|| VolumeBucket::new(probed));
        }
        probed
    }

    pub fn allows_prefetch(&self, path: &Path) -> bool {
        if let Ok(g) = self.inner.lock()
            && (!g.policy.prefetch_enabled || g.policy.mode == IoModeSetting::Conservative)
        {
            return false;
        }
        let vol = self.resolve_volume(path);
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        let Some(b) = g.volumes.get(&vol.volume_id) else {
            return false;
        };
        b.fg_active == 0 && b.fg_waiting == 0 && b.prefetch_allowed(&g.policy)
    }

    /// Acquire the reserved Foreground slot (`max = 1` per volume) for main-image I/O.
    /// Immediately marks `fg_waiting` so no new background reads start ahead of it.
    pub async fn acquire_foreground(self: &Arc<Self>, path: &Path) -> Option<ForegroundIoPermit> {
        let vol = self.resolve_volume(path);
        self.acquire_foreground_for_volume(vol.volume_id).await
    }

    pub async fn acquire_foreground_for_volume(
        self: &Arc<Self>,
        volume_id: u64,
    ) -> Option<ForegroundIoPermit> {
        {
            let mut g = self.inner.lock().ok()?;
            if g.shutting_down {
                return None;
            }
            let b = g
                .volumes
                .entry(volume_id)
                .or_insert_with(|| VolumeBucket::new(VolumeProfile::default()));
            if b.fg_active == 0 {
                b.fg_active = 1;
                return Some(ForegroundIoPermit {
                    gate: self.clone(),
                    volume_id,
                });
            }
            b.fg_waiting += 1;
        }

        loop {
            let notified = self.notify.notified();
            {
                let mut g = self.inner.lock().ok()?;
                if g.shutting_down {
                    if let Some(b) = g.volumes.get_mut(&volume_id) {
                        b.fg_waiting = b.fg_waiting.saturating_sub(1);
                    }
                    return None;
                }
                if let Some(b) = g.volumes.get_mut(&volume_id)
                    && b.fg_active == 0
                {
                    b.fg_waiting = b.fg_waiting.saturating_sub(1);
                    b.fg_active = 1;
                    return Some(ForegroundIoPermit {
                        gate: self.clone(),
                        volume_id,
                    });
                }
            }
            notified.await;
        }
    }

    /// Acquire a background I/O permit (`Scan`, `Thumbnail`, or `Prefetch`) on `path`'s volume.
    /// Yields whenever Foreground I/O is waiting or active on that volume, and aborts immediately
    /// if `cancel` is set or the gate is shutting down.
    pub async fn acquire_background(
        self: &Arc<Self>,
        path: &Path,
        kind: BackgroundWorkKind,
        cancel: &AtomicBool,
    ) -> Option<BackgroundIoPermit> {
        let vol = self.resolve_volume(path);
        self.acquire_background_for_volume(vol.volume_id, kind, cancel)
            .await
    }

    pub async fn acquire_background_for_volume(
        self: &Arc<Self>,
        volume_id: u64,
        kind: BackgroundWorkKind,
        cancel: &AtomicBool,
    ) -> Option<BackgroundIoPermit> {
        let mut counted_defer = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let notified = self.notify.notified();
            {
                let mut g = self.inner.lock().ok()?;
                if g.shutting_down || cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let policy = g.policy.clone();
                let b = g
                    .volumes
                    .entry(volume_id)
                    .or_insert_with(|| VolumeBucket::new(VolumeProfile::default()));

                if kind == BackgroundWorkKind::Prefetch && !b.prefetch_allowed(&policy) {
                    return None;
                }

                let eff = b.effective_profile(&policy);
                // Fast SSD allows 1 directory scan alongside foreground read AFTER foreground
                // has started, provided no foreground waiter is queued; Conservative blocks all
                // background work whenever fg_active > 0 or fg_waiting > 0.
                let fg_blocks = match (eff, kind) {
                    (EffectiveIoProfile::Fast, BackgroundWorkKind::Scan) => b.fg_waiting > 0,
                    _ => b.fg_active > 0 || b.fg_waiting > 0,
                };

                let limit = b.bg_limit(&policy);
                if !fg_blocks && b.bg_active < limit {
                    b.bg_active += 1;
                    return Some(BackgroundIoPermit {
                        gate: self.clone(),
                        volume_id,
                    });
                }

                if !counted_defer {
                    b.deferred_bg_admissions += 1;
                    counted_defer = true;
                }
            }

            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(std::time::Duration::from_millis(15)) => {
                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                }
            }
        }
    }

    /// Record observed I/O read/decode duration (`ms`) for adaptive hysteresis under `Auto` mode.
    pub fn observe_io_latency(&self, volume_id: u64, elapsed_ms: f64) {
        let Ok(mut g) = self.inner.lock() else {
            return;
        };
        let Some(b) = g.volumes.get_mut(&volume_id) else {
            return;
        };
        b.observed_samples += 1;
        if b.observed_samples == 1 {
            b.observed_read_ema_ms = elapsed_ms;
        } else {
            b.observed_read_ema_ms = b.observed_read_ema_ms * 0.7 + elapsed_ms * 0.3;
        }
        if b.observed_samples >= MIN_HYSTERESIS_SAMPLES {
            if b.observed_read_ema_ms >= SLOW_IO_DEMOTE_MS {
                b.demoted_slow = true;
            } else if b.observed_read_ema_ms <= FAST_IO_RECOVER_MS {
                b.demoted_slow = false;
            }
        }
    }

    pub fn diagnostics(&self) -> IoDiagnostics {
        let Ok(g) = self.inner.lock() else {
            return IoDiagnostics::default();
        };
        if let Some(b) = g.volumes.get(&g.last_volume_id) {
            let eff = b.effective_profile(&g.policy);
            IoDiagnostics {
                configured_mode: g.policy.mode,
                effective_profile: eff.as_str().to_owned(),
                detected_medium: b.profile.medium.as_str().to_owned(),
                fs_type: b.profile.fs_type_name.to_owned(),
                rotational: b.profile.rotational,
                bg_concurrency_limit: b.bg_limit(&g.policy),
                prefetch_allowed: b.prefetch_allowed(&g.policy),
                fg_inflight: b.fg_active + b.fg_waiting,
                bg_inflight: b.bg_active,
                deferred_bg_admissions: b.deferred_bg_admissions,
                observed_read_ema_ms: (b.observed_read_ema_ms * 100.0).round() / 100.0,
                observed_samples: b.observed_samples,
                prefetch_hits: g.prefetch_hits,
            }
        } else {
            IoDiagnostics {
                configured_mode: g.policy.mode,
                effective_profile: EffectiveIoProfile::Conservative.as_str().to_owned(),
                detected_medium: StorageMedium::Unknown.as_str().to_owned(),
                fs_type: "unknown".to_owned(),
                rotational: None,
                bg_concurrency_limit: 1,
                prefetch_allowed: false,
                fg_inflight: 0,
                bg_inflight: 0,
                deferred_bg_admissions: 0,
                observed_read_ema_ms: 0.0,
                observed_samples: 0,
                prefetch_hits: g.prefetch_hits,
            }
        }
    }

    fn release_foreground(&self, volume_id: u64) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(b) = g.volumes.get_mut(&volume_id)
        {
            b.fg_active = b.fg_active.saturating_sub(1);
        }
        self.notify.notify_waiters();
    }

    fn release_background(&self, volume_id: u64) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(b) = g.volumes.get_mut(&volume_id)
        {
            b.bg_active = b.bg_active.saturating_sub(1);
        }
        self.notify.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn conservative_hdd_blocks_background_while_foreground_active_and_caps_bg_to_1() {
        let hdd_profile = VolumeProfile {
            volume_id: 77,
            medium: StorageMedium::RotationalHdd,
            fs_type_name: "ext4",
            rotational: Some(true),
        };
        let gate = VolumeIoGate::with_seeded_profile(IoPolicyConfig::default(), hdd_profile);
        let cancel = Arc::new(AtomicBool::new(false));

        let fg = gate.acquire_foreground_for_volume(77).await.unwrap();
        assert!(!gate.diagnostics().prefetch_allowed);
        assert_eq!(gate.diagnostics().bg_concurrency_limit, 1);

        // Background thumbnail must NOT be admitted while fg is held
        let g_bg = gate.clone();
        let c_bg = cancel.clone();
        let bg_task = tokio::spawn(async move {
            g_bg.acquire_background_for_volume(77, BackgroundWorkKind::Thumbnail, &c_bg)
                .await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!bg_task.is_finished());
        assert!(gate.diagnostics().deferred_bg_admissions >= 1);

        // Release foreground -> background immediately acquires its single conservative slot
        drop(fg);
        let bg_permit = bg_task.await.unwrap().unwrap();
        assert_eq!(gate.diagnostics().bg_inflight, 1);

        // Second background request can be cancelled cooperatively while waiting
        let cancel2 = Arc::new(AtomicBool::new(false));
        let g_bg2 = gate.clone();
        let c_bg2 = cancel2.clone();
        let bg_task2 = tokio::spawn(async move {
            g_bg2
                .acquire_background_for_volume(77, BackgroundWorkKind::Thumbnail, &c_bg2)
                .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel2.store(true, Ordering::Relaxed);
        gate.notify.notify_waiters();
        assert!(bg_task2.await.unwrap().is_none());

        drop(bg_permit);
    }

    #[test]
    fn auto_mode_demotes_fast_ssd_on_sustained_high_latency_with_hysteresis() {
        let ssd = VolumeProfile {
            volume_id: 9,
            medium: StorageMedium::LocalSsd,
            fs_type_name: "ext4",
            rotational: Some(false),
        };
        let gate = VolumeIoGate::with_seeded_profile(IoPolicyConfig::default(), ssd);
        assert_eq!(gate.diagnostics().effective_profile, "fast");

        for _ in 0..4 {
            gate.observe_io_latency(9, 80.0);
        }
        assert_eq!(gate.diagnostics().effective_profile, "conservative");

        // Recovers only when EMA falls back <= 15 ms
        for _ in 0..10 {
            gate.observe_io_latency(9, 4.0);
        }
        assert_eq!(gate.diagnostics().effective_profile, "fast");
    }
}
