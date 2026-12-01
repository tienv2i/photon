//! Toolkit-agnostic async debug router with bounded pending queues,
//! finite deadlines, headless `Unsupported` handling, and shutdown cancellation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fw_protocol::{
    ERR_SHUTTING_DOWN, ERR_TARGET_UNAVAILABLE, ERR_TIMEOUT, ERR_UNSUPPORTED, ProtocolError,
};
use tokio::sync::{mpsc, oneshot};

use crate::contract::{
    CapabilitySet, DebugRequest, DebugResponse, DiagnosticsReport, GuiActionRequest,
    ScreenshotArtifact, ScreenshotRequest, UiTreeReport, WindowControlRequest,
    WindowGeometryReport, WindowResizeRequest,
};

pub const MIN_DEBUG_TIMEOUT_MS: u64 = 50;
pub const MAX_DEBUG_TIMEOUT_MS: u64 = 30_000;

pub enum GuiDebugCommand {
    CaptureScreenshot {
        request: ScreenshotRequest,
        reply: oneshot::Sender<Result<ScreenshotArtifact, ProtocolError>>,
    },
    CaptureUiTree {
        reply: oneshot::Sender<Result<UiTreeReport, ProtocolError>>,
    },
    PerformAction {
        request: GuiActionRequest,
        reply: oneshot::Sender<Result<bool, ProtocolError>>,
    },
    ResizeWindow {
        request: WindowResizeRequest,
        reply: oneshot::Sender<Result<WindowGeometryReport, ProtocolError>>,
    },
    WindowControl {
        request: WindowControlRequest,
        reply: oneshot::Sender<Result<WindowGeometryReport, ProtocolError>>,
    },
}

pub type GuiDebugReceiver = mpsc::Receiver<GuiDebugCommand>;

#[derive(Clone)]
pub struct DebugRouter {
    capabilities: CapabilitySet,
    gui_tx: Option<mpsc::Sender<GuiDebugCommand>>,
    wake_fn: Option<Arc<dyn Fn() + Send + Sync>>,
    shutting_down: Arc<AtomicBool>,
}

impl DebugRouter {
    /// Headless router with no GUI provider attached: screenshot/UI tree/GUI action
    /// deterministically return `ERR_UNSUPPORTED`.
    pub fn headless() -> Self {
        Self {
            capabilities: CapabilitySet::headless_default(),
            gui_tx: None,
            wake_fn: None,
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Create a GUI-backed router and its bounded receiver for the GUI event loop.
    pub fn with_gui_channel(
        capacity: usize,
        wake_fn: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> (Self, GuiDebugReceiver) {
        let (tx, rx) = mpsc::channel(capacity.max(4));
        (
            Self {
                capabilities: CapabilitySet::gui_default(),
                gui_tx: Some(tx),
                wake_fn,
                shutting_down: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }

    pub fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    pub fn mark_shutting_down(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    fn wake_gui(&self) {
        if let Some(wake) = &self.wake_fn {
            wake();
        }
    }

    pub async fn handle(
        &self,
        request: DebugRequest,
        build_diagnostics: impl FnOnce() -> DiagnosticsReport,
    ) -> Result<DebugResponse, ProtocolError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(ProtocolError::new(
                ERR_SHUTTING_DOWN,
                "instance is shutting down",
            ));
        }

        match request {
            DebugRequest::Inspect => Ok(DebugResponse::Inspect(build_diagnostics())),
            DebugRequest::Screenshot(req) => {
                let Some(tx) = &self.gui_tx else {
                    return Err(ProtocolError::new(
                        ERR_UNSUPPORTED,
                        "screenshot is unsupported in headless mode (no GUI provider attached)",
                    ));
                };
                let timeout = clamp_timeout(req.timeout_ms);
                let (reply_tx, reply_rx) = oneshot::channel();
                tx.send(GuiDebugCommand::CaptureScreenshot {
                    request: req,
                    reply: reply_tx,
                })
                .await
                .map_err(|_| {
                    ProtocolError::new(
                        ERR_TARGET_UNAVAILABLE,
                        "GUI window closed before accepting screenshot request",
                    )
                })?;
                self.wake_gui();

                let artifact = tokio::time::timeout(timeout, reply_rx)
                    .await
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TIMEOUT,
                            format!("screenshot timed out after {timeout:?}"),
                        )
                    })?
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TARGET_UNAVAILABLE,
                            "GUI window closed while capturing screenshot",
                        )
                    })??;
                Ok(DebugResponse::Screenshot(artifact))
            }
            DebugRequest::UiTree { timeout_ms } => {
                let Some(tx) = &self.gui_tx else {
                    return Err(ProtocolError::new(
                        ERR_UNSUPPORTED,
                        "ui_tree is unsupported in headless mode (no GUI provider attached)",
                    ));
                };
                let timeout = clamp_timeout(timeout_ms);
                let (reply_tx, reply_rx) = oneshot::channel();
                tx.send(GuiDebugCommand::CaptureUiTree { reply: reply_tx })
                    .await
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TARGET_UNAVAILABLE,
                            "GUI window is unavailable for ui_tree inspection",
                        )
                    })?;
                self.wake_gui();

                let report = tokio::time::timeout(timeout, reply_rx)
                    .await
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TIMEOUT,
                            format!("ui_tree timed out after {timeout:?}"),
                        )
                    })?
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TARGET_UNAVAILABLE,
                            "GUI window closed while building ui_tree",
                        )
                    })??;
                Ok(DebugResponse::UiTree(report))
            }
            DebugRequest::GuiAction(req) => {
                let Some(tx) = &self.gui_tx else {
                    return Err(ProtocolError::new(
                        ERR_UNSUPPORTED,
                        "gui_action is unsupported in headless mode",
                    ));
                };
                let timeout = clamp_timeout(req.timeout_ms);
                let request_id = req.request_id.clone();
                let target_id = req.target_id.clone();
                let (reply_tx, reply_rx) = oneshot::channel();
                tx.send(GuiDebugCommand::PerformAction {
                    request: req,
                    reply: reply_tx,
                })
                .await
                .map_err(|_| {
                    ProtocolError::new(ERR_TARGET_UNAVAILABLE, "GUI window is unavailable")
                })?;
                self.wake_gui();

                let handled = tokio::time::timeout(timeout, reply_rx)
                    .await
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TIMEOUT,
                            format!("gui_action timed out after {timeout:?}"),
                        )
                    })?
                    .map_err(|_| {
                        ProtocolError::new(
                            ERR_TARGET_UNAVAILABLE,
                            "GUI window closed during gui_action",
                        )
                    })??;
                Ok(DebugResponse::GuiActionAck {
                    request_id,
                    target_id,
                    handled,
                })
            }
            DebugRequest::ResizeWindow(req) => {
                let timeout = clamp_timeout(req.timeout_ms);
                let report = self
                    .dispatch_gui(timeout, "resize_window", |reply| {
                        GuiDebugCommand::ResizeWindow {
                            request: req,
                            reply,
                        }
                    })
                    .await?;
                Ok(DebugResponse::WindowGeometry(report))
            }
            DebugRequest::WindowControl(req) => {
                let timeout = clamp_timeout(req.timeout_ms);
                let report = self
                    .dispatch_gui(timeout, "window_control", |reply| {
                        GuiDebugCommand::WindowControl {
                            request: req,
                            reply,
                        }
                    })
                    .await?;
                Ok(DebugResponse::WindowGeometry(report))
            }
        }
    }

    async fn dispatch_gui<R>(
        &self,
        timeout: Duration,
        op_label: &'static str,
        build: impl FnOnce(oneshot::Sender<Result<R, ProtocolError>>) -> GuiDebugCommand,
    ) -> Result<R, ProtocolError> {
        let Some(tx) = &self.gui_tx else {
            return Err(ProtocolError::new(
                ERR_UNSUPPORTED,
                format!("{op_label} is unsupported in headless mode (no GUI provider attached)"),
            ));
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(build(reply_tx)).await.map_err(|_| {
            ProtocolError::new(
                ERR_TARGET_UNAVAILABLE,
                format!("GUI window is unavailable for {op_label}"),
            )
        })?;
        self.wake_gui();

        tokio::time::timeout(timeout, reply_rx)
            .await
            .map_err(|_| {
                ProtocolError::new(
                    ERR_TIMEOUT,
                    format!("{op_label} timed out after {timeout:?}"),
                )
            })?
            .map_err(|_| {
                ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("GUI window closed during {op_label}"),
                )
            })?
    }
}

fn clamp_timeout(ms: u64) -> Duration {
    Duration::from_millis(ms.clamp(MIN_DEBUG_TIMEOUT_MS, MAX_DEBUG_TIMEOUT_MS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{InstanceStatusReport, ReadinessMilestones};

    fn sample_diag() -> DiagnosticsReport {
        DiagnosticsReport {
            status: InstanceStatusReport {
                app_id: "io.test.App".to_owned(),
                display_name: "Test".to_owned(),
                profile: "sandbox".to_owned(),
                instance_id: "demo".to_owned(),
                mode: "headless".to_owned(),
                pid: 1,
                version: "0.1.0-dev".to_owned(),
                protocol_version: 1,
                boot_id: "boot-1".to_owned(),
                revision: 0,
                content_generation: 0,
                shutting_down: false,
                readiness: ReadinessMilestones::default(),
                capabilities: CapabilitySet::headless_default(),
            },
            recent_errors: Vec::new(),
            journal_path: None,
            log_dir: "/tmp".to_owned(),
            screenshot_dir: "/tmp".to_owned(),
        }
    }

    #[tokio::test]
    async fn headless_router_returns_unsupported_for_gui_debug_ops() {
        let router = DebugRouter::headless();
        let shot_err = router
            .handle(
                DebugRequest::Screenshot(ScreenshotRequest {
                    request_id: "s1".to_owned(),
                    target_window: None,
                    min_revision: None,
                    min_generation: None,
                    timeout_ms: 200,
                }),
                sample_diag,
            )
            .await
            .unwrap_err();
        assert_eq!(shot_err.code, ERR_UNSUPPORTED);

        let tree_err = router
            .handle(DebugRequest::UiTree { timeout_ms: 200 }, sample_diag)
            .await
            .unwrap_err();
        assert_eq!(tree_err.code, ERR_UNSUPPORTED);

        let inspect = router.handle(DebugRequest::Inspect, sample_diag).await;
        assert!(matches!(inspect, Ok(DebugResponse::Inspect(_))));

        let resize_err = router
            .handle(
                DebugRequest::ResizeWindow(WindowResizeRequest {
                    request_id: "r1".to_owned(),
                    width: 1200,
                    height: 775,
                    unit: crate::contract::ResizeUnit::Px,
                    unmaximize: true,
                    allow_below_min: false,
                    timeout_ms: 200,
                }),
                sample_diag,
            )
            .await
            .unwrap_err();
        assert_eq!(resize_err.code, ERR_UNSUPPORTED);

        let ctl_err = router
            .handle(
                DebugRequest::WindowControl(WindowControlRequest {
                    request_id: "w1".to_owned(),
                    action: crate::contract::WindowControlAction::WakeUp,
                    activation_token: None,
                    timeout_ms: 200,
                }),
                sample_diag,
            )
            .await
            .unwrap_err();
        assert_eq!(ctl_err.code, ERR_UNSUPPORTED);
    }

    #[tokio::test]
    async fn gui_router_reports_timeout_and_closed_target() {
        let (router, mut rx) = DebugRouter::with_gui_channel(4, None);

        // 1. Timeout when receiver accepts channel but never replies
        let hold = tokio::spawn(async move {
            let cmd = rx.recv().await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            drop(cmd);
        });
        let err = router
            .handle(
                DebugRequest::Screenshot(ScreenshotRequest {
                    request_id: "s-timeout".to_owned(),
                    target_window: None,
                    min_revision: None,
                    min_generation: None,
                    timeout_ms: 60,
                }),
                sample_diag,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, ERR_TIMEOUT);
        hold.await.unwrap();

        // 2. Receiver dropped -> TargetUnavailable
        let closed_err = router
            .handle(DebugRequest::UiTree { timeout_ms: 100 }, sample_diag)
            .await
            .unwrap_err();
        assert_eq!(closed_err.code, ERR_TARGET_UNAVAILABLE);
    }
}
