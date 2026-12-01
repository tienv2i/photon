//! Adaptive per-volume I/O admission controller (`VolumeIoGate`, `comp-dir-scan` L2).
//!
//! Coordinates concurrent storage operations across foreground reads and background
//! directory scans, thumbnail decodes, and directional prefetch so background work
//! never starves the user-facing foreground read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::{StorageMedium, VolumeProfile, probe_storage_profile};

const SLOW_IO_DEMOTE_MS: f64 = 45.0;
const FAST_IO_RECOVER_MS: f64 = 15.0;
const MIN_HYSTERESIS_SAMPLES: u64 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IoGateMode {
    #[default]
    Auto,
    Fast,
    Conservative,
    Manual,
}

impl IoGateMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fast => "fast",
            Self::Conservative => "conservative",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoGatePolicy {
    pub mode: IoGateMode,
    pub manual_bg_concurrency: u8,
    pub prefetch_enabled: bool,
}

impl Default for IoGatePolicy {
    fn default() -> Self {
        Self {
            mode: IoGateMode::Auto,
            manual_bg_concurrency: 2,
            prefetch_enabled: true,
        }
    }
}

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

#[derive(Debug, Clone, PartialEq)]
pub struct IoGateDiagnostics {
    pub configured_mode: IoGateMode,
    pub effective_profile: String,
    pub detected_medium: String,
    pub fs_type: String,
    pub rotational: Option<bool>,
    pub bg_concurrency_limit: usize,
    pub prefetch_allowed: bool,
    pub fg_inflight: usize,
    pub bg_inflight: usize,
    pub deferred_bg_admissions: u64,
    pub observed_read_ema_ms: f64,
    pub observed_samples: u64,
    pub prefetch_hits: u64,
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

    fn effective_profile(&self, policy: &IoGatePolicy) -> EffectiveIoProfile {
        match policy.mode {
            IoGateMode::Fast => EffectiveIoProfile::Fast,
            IoGateMode::Conservative => EffectiveIoProfile::Conservative,
            IoGateMode::Manual => EffectiveIoProfile::Manual,
            IoGateMode::Auto => {
                if self.profile.medium.prefers_fast_io() && !self.demoted_slow {
                    EffectiveIoProfile::Fast
                } else {
                    EffectiveIoProfile::Conservative
                }
            }
        }
    }

    fn bg_limit(&self, policy: &IoGatePolicy) -> usize {
        match self.effective_profile(policy) {
            EffectiveIoProfile::Fast => 2,
            EffectiveIoProfile::Conservative => 1,
            EffectiveIoProfile::Manual => usize::from(policy.manual_bg_concurrency.clamp(1, 4)),
        }
    }

    fn prefetch_allowed(&self, policy: &IoGatePolicy) -> bool {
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
    policy: IoGatePolicy,
    volumes: HashMap<u64, VolumeBucket>,
    dir_volume_cache: HashMap<PathBuf, VolumeProfile>,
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
    pub fn new(policy: IoGatePolicy) -> Arc<Self> {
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

    /// Create a gate with a synthetic `VolumeProfile` pre-seeded for deterministic unit tests.
    pub fn with_seeded_profile(policy: IoGatePolicy, profile: VolumeProfile) -> Arc<Self> {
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

    pub fn set_mode(&self, mode: IoGateMode) {
        if let Ok(mut g) = self.inner.lock() {
            g.policy.mode = mode;
        }
        self.notify.notify_waiters();
    }

    pub fn wake_waiters(&self) {
        self.notify.notify_waiters();
    }

    pub fn set_policy(&self, policy: IoGatePolicy) {
        if let Ok(mut g) = self.inner.lock() {
            g.policy = policy;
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

    /// Resolve and cache the `VolumeProfile` for a filesystem backing path.
    pub fn resolve_volume_backing(&self, backing: &Path) -> VolumeProfile {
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

    pub fn allows_prefetch_backing(&self, backing: &Path) -> bool {
        if let Ok(g) = self.inner.lock()
            && (!g.policy.prefetch_enabled || g.policy.mode == IoGateMode::Conservative)
        {
            return false;
        }
        let vol = self.resolve_volume_backing(backing);
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        let Some(b) = g.volumes.get(&vol.volume_id) else {
            return false;
        };
        b.fg_active == 0 && b.fg_waiting == 0 && b.prefetch_allowed(&g.policy)
    }

    pub async fn acquire_foreground_backing(
        self: &Arc<Self>,
        backing: &Path,
    ) -> Option<ForegroundIoPermit> {
        let vol = self.resolve_volume_backing(backing);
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

    pub async fn acquire_background_backing(
        self: &Arc<Self>,
        backing: &Path,
        kind: BackgroundWorkKind,
        cancel: &AtomicBool,
    ) -> Option<BackgroundIoPermit> {
        let vol = self.resolve_volume_backing(backing);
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

    pub fn diagnostics(&self) -> IoGateDiagnostics {
        let Ok(g) = self.inner.lock() else {
            return IoGateDiagnostics {
                configured_mode: IoGateMode::Auto,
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
                prefetch_hits: 0,
            };
        };
        if let Some(b) = g.volumes.get(&g.last_volume_id) {
            let eff = b.effective_profile(&g.policy);
            IoGateDiagnostics {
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
            IoGateDiagnostics {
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

    #[tokio::test]
    async fn conservative_hdd_blocks_background_and_caps_bg_to_1() {
        let hdd = VolumeProfile {
            volume_id: 77,
            medium: StorageMedium::RotationalHdd,
            fs_type_name: "ext4",
            rotational: Some(true),
        };
        let gate = VolumeIoGate::with_seeded_profile(IoGatePolicy::default(), hdd);
        let cancel = AtomicBool::new(false);
        let fg = gate.acquire_foreground_for_volume(77).await.unwrap();
        let bg = tokio::time::timeout(
            std::time::Duration::from_millis(30),
            gate.acquire_background_for_volume(77, BackgroundWorkKind::Thumbnail, &cancel),
        )
        .await;
        assert!(
            bg.is_err(),
            "background work must yield while foreground active"
        );
        drop(fg);
        let bg_after = gate
            .acquire_background_for_volume(77, BackgroundWorkKind::Thumbnail, &cancel)
            .await;
        assert!(bg_after.is_some());
    }
}
