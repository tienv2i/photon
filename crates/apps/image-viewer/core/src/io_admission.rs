//! Adaptive per-volume I/O admission controller for `viewer-core`, backed by L2
//! [`comp_dir_scan::io_gate::VolumeIoGate`].
//!
//! Resolves virtual container paths (`.cbz`/`.zip`/`.pdf`) to their physical container
//! backing file before delegating volume profiling and foreground/background scheduling to L2.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use comp_dir_scan::VolumeProfile;
pub use comp_dir_scan::io_gate::{
    BackgroundIoPermit, BackgroundWorkKind, EffectiveIoProfile, ForegroundIoPermit, IoGateMode,
    IoGatePolicy, VolumeIoGate as SharedVolumeIoGate,
};
use viewer_protocol::{IoDiagnostics, IoModeSetting, IoPolicyConfig};

fn to_gate_mode(mode: IoModeSetting) -> IoGateMode {
    match mode {
        IoModeSetting::Auto => IoGateMode::Auto,
        IoModeSetting::Fast => IoGateMode::Fast,
        IoModeSetting::Conservative => IoGateMode::Conservative,
        IoModeSetting::Manual => IoGateMode::Manual,
    }
}

fn from_gate_mode(mode: IoGateMode) -> IoModeSetting {
    match mode {
        IoGateMode::Auto => IoModeSetting::Auto,
        IoGateMode::Fast => IoModeSetting::Fast,
        IoGateMode::Conservative => IoModeSetting::Conservative,
        IoGateMode::Manual => IoModeSetting::Manual,
    }
}

fn to_gate_policy(policy: &IoPolicyConfig) -> IoGatePolicy {
    IoGatePolicy {
        mode: to_gate_mode(policy.mode),
        manual_bg_concurrency: policy.manual_bg_concurrency,
        prefetch_enabled: policy.prefetch_enabled,
    }
}

fn backing_path(path: &Path) -> PathBuf {
    comp_open::VirtualEntryRef::parse(path)
        .map(|v| v.container_path().to_path_buf())
        .unwrap_or_else(|| path.to_path_buf())
}

pub struct VolumeIoGate {
    inner: Arc<SharedVolumeIoGate>,
}

impl VolumeIoGate {
    pub fn new(policy: IoPolicyConfig) -> Arc<Self> {
        Arc::new(Self {
            inner: SharedVolumeIoGate::new(to_gate_policy(&policy)),
        })
    }

    pub fn with_seeded_profile(policy: IoPolicyConfig, profile: VolumeProfile) -> Arc<Self> {
        Arc::new(Self {
            inner: SharedVolumeIoGate::with_seeded_profile(to_gate_policy(&policy), profile),
        })
    }

    pub fn set_mode(&self, mode: IoModeSetting) {
        self.inner.set_mode(to_gate_mode(mode));
    }

    pub fn mark_shutting_down(&self) {
        self.inner.mark_shutting_down();
    }

    pub fn record_prefetch_hit(&self) {
        self.inner.record_prefetch_hit();
    }

    pub fn resolve_volume(&self, path: &Path) -> VolumeProfile {
        let backing = backing_path(path);
        self.inner.resolve_volume_backing(&backing)
    }

    pub fn allows_prefetch(&self, path: &Path) -> bool {
        let backing = backing_path(path);
        self.inner.allows_prefetch_backing(&backing)
    }

    pub async fn acquire_foreground(&self, path: &Path) -> Option<ForegroundIoPermit> {
        let backing = backing_path(path);
        self.inner.acquire_foreground_backing(&backing).await
    }

    pub async fn acquire_foreground_for_volume(
        &self,
        volume_id: u64,
    ) -> Option<ForegroundIoPermit> {
        self.inner.acquire_foreground_for_volume(volume_id).await
    }

    pub async fn acquire_background(
        &self,
        path: &Path,
        kind: BackgroundWorkKind,
        cancel: &AtomicBool,
    ) -> Option<BackgroundIoPermit> {
        let backing = backing_path(path);
        self.inner
            .acquire_background_backing(&backing, kind, cancel)
            .await
    }

    pub async fn acquire_background_for_volume(
        &self,
        volume_id: u64,
        kind: BackgroundWorkKind,
        cancel: &AtomicBool,
    ) -> Option<BackgroundIoPermit> {
        self.inner
            .acquire_background_for_volume(volume_id, kind, cancel)
            .await
    }

    pub fn observe_io_latency(&self, volume_id: u64, elapsed_ms: f64) {
        self.inner.observe_io_latency(volume_id, elapsed_ms);
    }

    pub fn diagnostics(&self) -> IoDiagnostics {
        let d = self.inner.diagnostics();
        IoDiagnostics {
            configured_mode: from_gate_mode(d.configured_mode),
            effective_profile: d.effective_profile,
            detected_medium: d.detected_medium,
            fs_type: d.fs_type,
            rotational: d.rotational,
            bg_concurrency_limit: d.bg_concurrency_limit,
            prefetch_allowed: d.prefetch_allowed,
            fg_inflight: d.fg_inflight,
            bg_inflight: d.bg_inflight,
            deferred_bg_admissions: d.deferred_bg_admissions,
            observed_read_ema_ms: d.observed_read_ema_ms,
            observed_samples: d.observed_samples,
            prefetch_hits: d.prefetch_hits,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comp_dir_scan::StorageMedium;
    use std::sync::atomic::Ordering;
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

        let g_bg = gate.clone();
        let c_bg = cancel.clone();
        let bg_task = tokio::spawn(async move {
            g_bg.acquire_background_for_volume(77, BackgroundWorkKind::Thumbnail, &c_bg)
                .await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!bg_task.is_finished());
        assert!(gate.diagnostics().deferred_bg_admissions >= 1);

        drop(fg);
        let bg_permit = bg_task.await.unwrap().unwrap();
        assert_eq!(gate.diagnostics().bg_inflight, 1);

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
        gate.inner.wake_waiters();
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

        for _ in 0..10 {
            gate.observe_io_latency(9, 4.0);
        }
        assert_eq!(gate.diagnostics().effective_profile, "fast");
    }
}
