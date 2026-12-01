//! Monotonic startup/operation milestone tracker and bounded error ring buffer.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use fw_storage::now_ms;

use crate::contract::ReadinessMilestones;

const MAX_RECENT_ERRORS: usize = 32;

struct Inner {
    milestones: ReadinessMilestones,
    recent_errors: VecDeque<String>,
    shutting_down: bool,
}

#[derive(Clone)]
pub struct MilestoneTracker {
    boot_instant: Instant,
    boot_id: Arc<str>,
    inner: Arc<Mutex<Inner>>,
}

impl MilestoneTracker {
    pub fn new() -> Self {
        let started_at_ms = now_ms();
        let boot_id = format!("boot-{started_at_ms}-{}", std::process::id());
        Self {
            boot_instant: Instant::now(),
            boot_id: Arc::from(boot_id),
            inner: Arc::new(Mutex::new(Inner {
                milestones: ReadinessMilestones {
                    started_at_ms,
                    core_ready_ms: None,
                    control_ready_ms: None,
                    content_ready_ms: None,
                    gui_frame_ready_ms: None,
                },
                recent_errors: VecDeque::new(),
                shutting_down: false,
            })),
        }
    }

    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.boot_instant.elapsed().as_secs_f64() * 1000.0
    }

    pub fn mark_core_ready(&self) -> f64 {
        let ms = self.elapsed_ms();
        if let Ok(mut g) = self.inner.lock() {
            g.milestones.core_ready_ms.get_or_insert(ms);
        }
        ms
    }

    pub fn mark_control_ready(&self) -> f64 {
        let ms = self.elapsed_ms();
        if let Ok(mut g) = self.inner.lock() {
            g.milestones.control_ready_ms.get_or_insert(ms);
        }
        ms
    }

    pub fn mark_content_ready(&self) -> f64 {
        let ms = self.elapsed_ms();
        if let Ok(mut g) = self.inner.lock() {
            g.milestones.content_ready_ms.get_or_insert(ms);
        }
        ms
    }

    pub fn mark_gui_frame_ready(&self) -> f64 {
        let ms = self.elapsed_ms();
        if let Ok(mut g) = self.inner.lock() {
            g.milestones.gui_frame_ready_ms.get_or_insert(ms);
        }
        ms
    }

    pub fn mark_shutting_down(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.shutting_down = true;
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.inner.lock().map(|g| g.shutting_down).unwrap_or(false)
    }

    pub fn record_error(&self, message: impl Into<String>) {
        if let Ok(mut g) = self.inner.lock() {
            if g.recent_errors.len() >= MAX_RECENT_ERRORS {
                g.recent_errors.pop_front();
            }
            g.recent_errors.push_back(message.into());
        }
    }

    pub fn recent_errors(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|g| g.recent_errors.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> ReadinessMilestones {
        self.inner
            .lock()
            .map(|g| g.milestones.clone())
            .unwrap_or_default()
    }
}

impl Default for MilestoneTracker {
    fn default() -> Self {
        Self::new()
    }
}
