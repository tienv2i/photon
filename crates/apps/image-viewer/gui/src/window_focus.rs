//! Cross-platform window restore (unminimize) & raise/focus helper.
//!
//! `egui::ViewportCommand::{Minimized(false), Focus}` alone is ignored on Wayland
//! inside `winit` 0.30 (`set_minimized(false)` and `focus_window()` are no-ops).
//! When a second process forwards `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID`
//! over IPC via `ViewerCommand::ActivateWindow`, we use the compositor's
//! `xdg_activation_v1` protocol directly on the active `wl_surface`, and fall back
//! to `RequestUserAttention(Critical)` + `winit` native methods on X11/Windows.

use std::sync::{Arc, Mutex};

use eframe::egui;

#[derive(Default)]
pub struct WindowFocusHelper {
    clear_attention_on_focus: bool,
    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "android",
            target_os = "ios",
            target_os = "redox"
        ))
    ))]
    wayland: Option<wayland_impl::WaylandActivator>,
    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "android",
            target_os = "ios",
            target_os = "redox"
        ))
    ))]
    wayland_init_attempted: bool,
}

impl WindowFocusHelper {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies a pending restore/raise request on the main GUI thread.
    pub fn restore_and_focus(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        activation_token: Option<String>,
    ) {
        if let Some(win) = frame.winit_window() {
            win.set_visible(true);
            win.set_minimized(false);
            win.focus_window();

            #[cfg(all(
                unix,
                not(any(
                    target_os = "macos",
                    target_os = "android",
                    target_os = "ios",
                    target_os = "redox"
                ))
            ))]
            if let Some(token) = activation_token.as_deref().filter(|t| !t.is_empty()) {
                if !self.wayland_init_attempted {
                    self.wayland_init_attempted = true;
                    self.wayland = wayland_impl::WaylandActivator::try_from_window(win.as_ref());
                }
                if let Some(activator) = &self.wayland {
                    activator.activate(token);
                }
            }
        }

        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // When no external XDG activation token was provided (or on X11/Windows),
        // Critical user attention requests compositor activation / taskbar attention.
        if activation_token
            .as_deref()
            .is_none_or(|token| token.trim().is_empty())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Critical,
            ));
            self.clear_attention_on_focus = true;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
    }

    /// Clears any residual attention flag once the window actually receives focus.
    pub fn sync_attention_state(&mut self, ctx: &egui::Context) {
        if self.clear_attention_on_focus && ctx.input(|i| i.focused) {
            self.clear_attention_on_focus = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Reset,
            ));
        }
    }
}

/// Thread-safe slot holding the most recent external activation token (if any).
pub type PendingActivationTokenSlot = Arc<Mutex<Option<String>>>;

#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "android",
        target_os = "ios",
        target_os = "redox"
    ))
))]
mod wayland_impl {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{self, GlobalListContents};
    use wayland_client::protocol::wl_registry::WlRegistry;
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    struct WaylandEmptyState;

    impl Dispatch<WlRegistry, GlobalListContents> for WaylandEmptyState {
        fn event(
            _state: &mut Self,
            _proxy: &WlRegistry,
            _event: <WlRegistry as Proxy>::Event,
            _data: &GlobalListContents,
            _conn: &Connection,
            _qhandle: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<XdgActivationV1, ()> for WaylandEmptyState {
        fn event(
            _state: &mut Self,
            _proxy: &XdgActivationV1,
            _event: <XdgActivationV1 as Proxy>::Event,
            _data: &(),
            _conn: &Connection,
            _qhandle: &QueueHandle<Self>,
        ) {
        }
    }

    pub struct WaylandActivator {
        conn: Connection,
        xdg_activation: XdgActivationV1,
        wl_surface: WlSurface,
        _queue: EventQueue<WaylandEmptyState>,
    }

    impl WaylandActivator {
        pub fn try_from_window<W>(win: &W) -> Option<Self>
        where
            W: HasDisplayHandle + HasWindowHandle,
        {
            let Ok(dh) = win.display_handle() else {
                return None;
            };
            let Ok(wh) = win.window_handle() else {
                return None;
            };
            let (RawDisplayHandle::Wayland(wd), RawWindowHandle::Wayland(ww)) =
                (dh.as_raw(), wh.as_raw())
            else {
                return None;
            };

            // SAFETY: `win` is alive on the main event-loop thread and lives as long
            // as `ViewerEguiApp`, outliving this guest `Connection` (`Drop` destroys
            // our bound `XdgActivationV1` proxy without closing the display).
            let backend = unsafe { Backend::from_foreign_display(wd.display.as_ptr().cast()) };
            let conn = Connection::from_backend(backend);
            let Ok((globals, mut queue)) = globals::registry_queue_init::<WaylandEmptyState>(&conn)
            else {
                return None;
            };
            let Ok(xdg_activation) =
                globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ())
            else {
                return None;
            };
            // Ensure initial global roundtrip completes before calling activate.
            let _ = queue.roundtrip(&mut WaylandEmptyState);

            // SAFETY: `ww.surface` is the live `wl_surface` owned by `winit::Window`.
            let Ok(surface_id) =
                (unsafe { ObjectId::from_ptr(WlSurface::interface(), ww.surface.as_ptr().cast()) })
            else {
                xdg_activation.destroy();
                let _ = conn.flush();
                return None;
            };
            let Ok(wl_surface) = WlSurface::from_id(&conn, surface_id) else {
                xdg_activation.destroy();
                let _ = conn.flush();
                return None;
            };

            Some(Self {
                conn,
                xdg_activation,
                wl_surface,
                _queue: queue,
            })
        }

        pub fn activate(&self, token: &str) {
            self.xdg_activation
                .activate(token.to_owned(), &self.wl_surface);
            let _ = self.conn.flush();
        }
    }

    impl Drop for WaylandActivator {
        fn drop(&mut self) {
            self.xdg_activation.destroy();
            let _ = self.conn.flush();
        }
    }
}
