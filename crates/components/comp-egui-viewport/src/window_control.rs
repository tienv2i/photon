//! Cross-platform multi-frame window resize, wake-up, and restore state machine for `egui`.
//!
//! Why multi-frame?
//! - On Wayland (`winit` + KWin/GNOME), `request_inner_size` is silently ignored while the window is
//!   maximized, fullscreen, or tiled, and `Maximized(false)` / `Fullscreen(false)` only take effect
//!   asynchronously on a subsequent `xdg_toplevel::configure` frame.
//! - `ViewportCommand::InnerSize` takes logical points (`pt`), which `egui-winit` multiplies by
//!   `pixels_per_point` (`native_ppp * zoom_factor`), while `content_rect()` updates on the next
//!   frame after `glow`/`wgpu` resizes the surface.

use std::time::{Duration, Instant};

use egui::{Context, Vec2, ViewportCommand};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowResizeUnit {
    PhysicalPx,
    LogicalPt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControlKind {
    WakeUp,
    Restore,
    Unmaximize,
    Maximize,
    Minimize,
}

#[derive(Debug, Clone, Copy)]
pub struct WindowResizeSpec {
    pub width: u32,
    pub height: u32,
    pub unit: WindowResizeUnit,
    pub unmaximize: bool,
    pub allow_below_min: bool,
    pub min_inner_size_pt: [f32; 2],
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy)]
pub enum WindowCommandSpec {
    Resize(WindowResizeSpec),
    Control {
        kind: WindowControlKind,
        timeout: Duration,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowGeometrySnapshot {
    pub width_px: u32,
    pub height_px: u32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub pixels_per_point: f32,
    pub visible: Option<bool>,
    pub minimized: Option<bool>,
    pub maximized: Option<bool>,
    pub fullscreen: Option<bool>,
    pub focused: Option<bool>,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WindowCommandOutcome {
    Completed(WindowGeometrySnapshot),
    Failed { code: &'static str, message: String },
}

enum OpState {
    ResizePrepareStateless {
        spec: WindowResizeSpec,
        sent_unmaximize: bool,
    },
    ResizeVerify {
        spec: WindowResizeSpec,
        target_pt: [f32; 2],
        ppp: f32,
        issued_count: u8,
        last_issued_at: Instant,
        frames_since_issue: u8,
    },
    ControlIssue {
        kind: WindowControlKind,
    },
    ControlSettle {
        kind: WindowControlKind,
        frames_waited: u8,
    },
}

struct ActiveOp {
    started_at: Instant,
    deadline: Instant,
    state: OpState,
}

#[derive(Default)]
pub struct WindowCommandController {
    active: Option<ActiveOp>,
}

impl WindowCommandController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_idle(&self) -> bool {
        self.active.is_none()
    }

    pub fn enqueue(&mut self, spec: WindowCommandSpec) -> Option<WindowCommandOutcome> {
        if self.active.is_some() {
            return Some(WindowCommandOutcome::Failed {
                code: "invalid_request",
                message: "another window command is already in progress".to_owned(),
            });
        }
        let now = Instant::now();
        match spec {
            WindowCommandSpec::Resize(rspec) => {
                if rspec.width < 200 || rspec.height < 200 {
                    return Some(WindowCommandOutcome::Failed {
                        code: "invalid_request",
                        message: format!(
                            "requested window size {}x{} is below safety floor (200x200)",
                            rspec.width, rspec.height
                        ),
                    });
                }
                self.active = Some(ActiveOp {
                    started_at: now,
                    deadline: now + rspec.timeout.max(Duration::from_millis(100)),
                    state: OpState::ResizePrepareStateless {
                        spec: rspec,
                        sent_unmaximize: false,
                    },
                });
            }
            WindowCommandSpec::Control { kind, timeout } => {
                self.active = Some(ActiveOp {
                    started_at: now,
                    deadline: now + timeout.max(Duration::from_millis(100)),
                    state: OpState::ControlIssue { kind },
                });
            }
        }
        None
    }

    /// Advance the active command by one UI frame. Returns `Some(outcome)` once finished.
    pub fn step(&mut self, ctx: &Context) -> Option<WindowCommandOutcome> {
        let mut op = self.active.take()?;
        let now = Instant::now();

        if now >= op.deadline {
            return Some(timeout_failure(&op.state, ctx));
        }

        match op.state {
            OpState::ResizePrepareStateless {
                spec,
                sent_unmaximize,
            } => {
                let ppp = ctx.pixels_per_point().clamp(0.5, 4.0);
                let target_pt = match spec.unit {
                    WindowResizeUnit::PhysicalPx => {
                        [spec.width as f32 / ppp, spec.height as f32 / ppp]
                    }
                    WindowResizeUnit::LogicalPt => [spec.width as f32, spec.height as f32],
                };
                if !spec.allow_below_min
                    && (target_pt[0] + 0.5 < spec.min_inner_size_pt[0]
                        || target_pt[1] + 0.5 < spec.min_inner_size_pt[1])
                {
                    let min_w_px = (spec.min_inner_size_pt[0] * ppp).round() as u32;
                    let min_h_px = (spec.min_inner_size_pt[1] * ppp).round() as u32;
                    return Some(WindowCommandOutcome::Failed {
                        code: "invalid_request",
                        message: format!(
                            "requested size ({:.0}x{:.0} pt) is below min_inner_size ({:.0}x{:.0} pt / {}x{} px at ppp={:.2}); pass allow_below_min to override",
                            target_pt[0],
                            target_pt[1],
                            spec.min_inner_size_pt[0],
                            spec.min_inner_size_pt[1],
                            min_w_px,
                            min_h_px,
                            ppp,
                        ),
                    });
                }

                let (is_min, is_max, is_fs) = ctx.input(|i| {
                    let vp = i.viewport();
                    (
                        vp.minimized == Some(true),
                        vp.maximized == Some(true),
                        vp.fullscreen == Some(true),
                    )
                });
                if (is_max || is_fs) && !spec.unmaximize {
                    return Some(WindowCommandOutcome::Failed {
                        code: "invalid_request",
                        message: "window is maximized or fullscreen and unmaximize=false"
                            .to_owned(),
                    });
                }

                if is_min || is_max || is_fs {
                    if !sent_unmaximize {
                        if is_min {
                            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        }
                        if is_fs {
                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        }
                        if is_max {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                        }
                    }
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint_after(Duration::from_millis(16));
                    op.state = OpState::ResizePrepareStateless {
                        spec,
                        sent_unmaximize: true,
                    };
                    self.active = Some(op);
                    return None;
                }

                issue_resize_commands(ctx, &spec, target_pt);
                op.state = OpState::ResizeVerify {
                    spec,
                    target_pt,
                    ppp,
                    issued_count: 1,
                    last_issued_at: now,
                    frames_since_issue: 0,
                };
                self.active = Some(op);
                None
            }

            OpState::ResizeVerify {
                spec,
                target_pt,
                ppp,
                mut issued_count,
                mut last_issued_at,
                mut frames_since_issue,
            } => {
                frames_since_issue = frames_since_issue.saturating_add(1);
                let snap = snapshot_geometry(ctx, op.started_at.elapsed().as_secs_f64() * 1000.0);

                if frames_since_issue >= 1 && resize_converged(&spec, target_pt, &snap) {
                    return Some(WindowCommandOutcome::Completed(snap));
                }

                if issued_count < 3 && last_issued_at.elapsed() >= Duration::from_millis(80) {
                    issue_resize_commands(ctx, &spec, target_pt);
                    issued_count += 1;
                    last_issued_at = now;
                } else {
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint_after(Duration::from_millis(16));
                }

                op.state = OpState::ResizeVerify {
                    spec,
                    target_pt,
                    ppp,
                    issued_count,
                    last_issued_at,
                    frames_since_issue,
                };
                self.active = Some(op);
                None
            }

            OpState::ControlIssue { kind } => {
                match kind {
                    WindowControlKind::WakeUp => {
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ));
                    }
                    WindowControlKind::Restore => {
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    WindowControlKind::Unmaximize => {
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                    }
                    WindowControlKind::Maximize => {
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                    }
                    WindowControlKind::Minimize => {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                }
                ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint_after(Duration::from_millis(16));
                op.state = OpState::ControlSettle {
                    kind,
                    frames_waited: 0,
                };
                self.active = Some(op);
                None
            }

            OpState::ControlSettle {
                kind,
                mut frames_waited,
            } => {
                frames_waited = frames_waited.saturating_add(1);
                let snap = snapshot_geometry(ctx, op.started_at.elapsed().as_secs_f64() * 1000.0);
                let settled = match kind {
                    WindowControlKind::WakeUp => {
                        if snap.focused == Some(true) {
                            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                                egui::UserAttentionType::Reset,
                            ));
                        }
                        snap.minimized != Some(true) && frames_waited >= 1
                    }
                    WindowControlKind::Restore => {
                        snap.minimized != Some(true)
                            && snap.maximized != Some(true)
                            && snap.fullscreen != Some(true)
                            && frames_waited >= 1
                    }
                    WindowControlKind::Unmaximize => {
                        snap.maximized != Some(true)
                            && snap.fullscreen != Some(true)
                            && frames_waited >= 1
                    }
                    WindowControlKind::Maximize => {
                        snap.maximized == Some(true) || frames_waited >= 4
                    }
                    WindowControlKind::Minimize => {
                        snap.minimized == Some(true) || frames_waited >= 2
                    }
                };
                if settled {
                    return Some(WindowCommandOutcome::Completed(snap));
                }
                ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint_after(Duration::from_millis(16));
                op.state = OpState::ControlSettle {
                    kind,
                    frames_waited,
                };
                self.active = Some(op);
                None
            }
        }
    }
}

fn issue_resize_commands(ctx: &Context, spec: &WindowResizeSpec, target_pt: [f32; 2]) {
    if spec.allow_below_min {
        let min_w = target_pt[0].min(spec.min_inner_size_pt[0]).max(200.0);
        let min_h = target_pt[1].min(spec.min_inner_size_pt[1]).max(200.0);
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(min_w, min_h)));
    }
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
        target_pt[0],
        target_pt[1],
    )));
    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
    ctx.request_repaint();
}

fn resize_converged(
    spec: &WindowResizeSpec,
    target_pt: [f32; 2],
    snap: &WindowGeometrySnapshot,
) -> bool {
    match spec.unit {
        WindowResizeUnit::PhysicalPx => {
            (i64::from(snap.width_px) - i64::from(spec.width)).abs() <= 2
                && (i64::from(snap.height_px) - i64::from(spec.height)).abs() <= 2
        }
        WindowResizeUnit::LogicalPt => {
            (snap.width_pt - target_pt[0]).abs() <= 2.0
                && (snap.height_pt - target_pt[1]).abs() <= 2.0
        }
    }
}

pub fn snapshot_geometry(ctx: &Context, elapsed_ms: f64) -> WindowGeometrySnapshot {
    let rect = ctx.content_rect();
    let ppp = ctx.pixels_per_point().clamp(0.5, 4.0);
    let width_pt = rect.width().max(1.0);
    let height_pt = rect.height().max(1.0);
    let (visible, minimized, maximized, fullscreen, focused) = ctx.input(|i| {
        let vp = i.viewport();
        (
            vp.visible(),
            vp.minimized,
            vp.maximized,
            vp.fullscreen,
            vp.focused,
        )
    });
    WindowGeometrySnapshot {
        width_px: (width_pt * ppp).round().max(1.0) as u32,
        height_px: (height_pt * ppp).round().max(1.0) as u32,
        width_pt,
        height_pt,
        pixels_per_point: ppp,
        visible,
        minimized,
        maximized,
        fullscreen,
        focused,
        elapsed_ms,
    }
}

fn timeout_failure(state: &OpState, ctx: &Context) -> WindowCommandOutcome {
    let snap = snapshot_geometry(ctx, 0.0);
    match state {
        OpState::ResizePrepareStateless { .. } => WindowCommandOutcome::Failed {
            code: "barrier_unmet",
            message: format!(
                "timed out waiting for window to leave maximized/fullscreen/minimized state \
                 (maximized={:?}, fullscreen={:?}, minimized={:?})",
                snap.maximized, snap.fullscreen, snap.minimized
            ),
        },
        OpState::ResizeVerify {
            spec,
            target_pt,
            ppp,
            ..
        } => WindowCommandOutcome::Failed {
            code: "barrier_unmet",
            message: format!(
                "window resize did not converge before deadline (actual={}x{} px / {:.1}x{:.1} pt, \
                 requested={}x{} {:?} / {:.1}x{:.1} pt at ppp={:.2}; window may be tiled or constrained by compositor)",
                snap.width_px,
                snap.height_px,
                snap.width_pt,
                snap.height_pt,
                spec.width,
                spec.height,
                spec.unit,
                target_pt[0],
                target_pt[1],
                ppp,
            ),
        },
        OpState::ControlIssue { kind } | OpState::ControlSettle { kind, .. } => {
            WindowCommandOutcome::Failed {
                code: "barrier_unmet",
                message: format!(
                    "window control {kind:?} did not settle before deadline (minimized={:?}, maximized={:?}, fullscreen={:?})",
                    snap.minimized, snap.maximized, snap.fullscreen
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Rect};

    fn run_frame(
        ctx: &Context,
        ctl: &mut WindowCommandController,
        size_pt: [f32; 2],
        ppp: f32,
        maximized: Option<bool>,
    ) -> (Option<WindowCommandOutcome>, Vec<ViewportCommand>) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(size_pt[0], size_pt[1]),
            )),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .and_modify(|vp| {
                vp.maximized = maximized;
                vp.minimized = Some(false);
                vp.fullscreen = Some(false);
            });
        ctx.set_pixels_per_point(ppp);
        let mut outcome = None;
        let mut out = ctx.run_ui(input, |ui| {
            outcome = ctl.step(ui.ctx());
        });
        out.textures_delta.clear();
        let cmds = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.commands.clone())
            .unwrap_or_default();
        (outcome, cmds)
    }

    #[test]
    fn resize_rejects_below_min_unless_allowed() {
        let ctx = Context::default();
        let mut ctl = WindowCommandController::new();
        assert!(
            ctl.enqueue(WindowCommandSpec::Resize(WindowResizeSpec {
                width: 1024,
                height: 620,
                unit: WindowResizeUnit::PhysicalPx,
                unmaximize: true,
                allow_below_min: false,
                min_inner_size_pt: [960.0, 620.0],
                timeout: Duration::from_secs(2),
            }))
            .is_none()
        );
        let (out, _) = run_frame(&ctx, &mut ctl, [1200.0, 800.0], 1.25, Some(false));
        assert!(matches!(
            out,
            Some(WindowCommandOutcome::Failed {
                code: "invalid_request",
                ..
            })
        ));
    }

    #[test]
    fn resize_unmaximizes_first_then_issues_inner_size_and_verifies() {
        let ctx = Context::default();
        let mut ctl = WindowCommandController::new();
        assert!(
            ctl.enqueue(WindowCommandSpec::Resize(WindowResizeSpec {
                width: 1200,
                height: 775,
                unit: WindowResizeUnit::PhysicalPx,
                unmaximize: true,
                allow_below_min: false,
                min_inner_size_pt: [960.0, 620.0],
                timeout: Duration::from_secs(2),
            }))
            .is_none()
        );

        // Frame 1: window is maximized -> only Maximized(false) should be emitted, NOT InnerSize yet.
        let (out1, cmds1) = run_frame(&ctx, &mut ctl, [1536.0, 800.0], 1.25, Some(true));
        assert!(out1.is_none());
        assert!(cmds1.contains(&ViewportCommand::Maximized(false)));
        assert!(
            !cmds1
                .iter()
                .any(|c| matches!(c, ViewportCommand::InnerSize(_)))
        );

        // Frame 2: compositor reported unmaximized -> InnerSize(960, 620) is issued.
        let (out2, cmds2) = run_frame(&ctx, &mut ctl, [1536.0, 800.0], 1.25, Some(false));
        assert!(out2.is_none());
        assert!(cmds2.iter().any(|c| matches!(
            c,
            ViewportCommand::InnerSize(v) if (v.x - 960.0).abs() < 0.1 && (v.y - 620.0).abs() < 0.1
        )));

        // Frame 3: viewport now has 960x620 pt (1200x775 px at 1.25x) -> Completed!
        let (out3, _) = run_frame(&ctx, &mut ctl, [960.0, 620.0], 1.25, Some(false));
        match out3 {
            Some(WindowCommandOutcome::Completed(snap)) => {
                assert_eq!(snap.width_px, 1200);
                assert_eq!(snap.height_px, 775);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
    }

    #[test]
    fn restore_and_wake_up_emit_expected_viewport_commands() {
        let ctx = Context::default();
        let mut ctl = WindowCommandController::new();
        ctl.enqueue(WindowCommandSpec::Control {
            kind: WindowControlKind::Restore,
            timeout: Duration::from_secs(2),
        });
        let (out1, cmds1) = run_frame(&ctx, &mut ctl, [1000.0, 700.0], 1.0, Some(true));
        assert!(out1.is_none());
        assert!(cmds1.contains(&ViewportCommand::Visible(true)));
        assert!(cmds1.contains(&ViewportCommand::Minimized(false)));
        assert!(cmds1.contains(&ViewportCommand::Maximized(false)));
        assert!(cmds1.contains(&ViewportCommand::Fullscreen(false)));

        let (out2, _) = run_frame(&ctx, &mut ctl, [1000.0, 700.0], 1.0, Some(false));
        assert!(matches!(out2, Some(WindowCommandOutcome::Completed(_))));
    }
}
