//! Cross-platform window restore (unminimize), raise/focus, and Wayland
//! `xdg_activation_v1` token exchange (`mint` + `activate`).
//!
//! `egui::ViewportCommand::{Minimized(false), Focus}` alone is ignored on Wayland
//! inside `winit` 0.30 (`set_minimized(false)` and `focus_window()` are no-ops).
//! Sharing this helper in `comp-egui-kit` via `raw-window-handle` keeps `comp-egui-kit`
//! free of `eframe`/`winit` dependencies while unifying focus & companion activation
//! across Image Viewer, Image Manager, and Image Editor.

use std::sync::{Arc, Mutex};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// Thread-safe slot holding the most recent external activation token (if any).
pub type PendingActivationTokenSlot = Arc<Mutex<Option<String>>>;

/// Helper managing Wayland `xdg_activation_v1` mint/activate and fallback attention state.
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
    wayland: Option<wayland_impl::WaylandActivation>,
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

    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "android",
            target_os = "ios",
            target_os = "redox"
        ))
    ))]
    fn ensure_wayland<W>(&mut self, win: Option<&W>) -> Option<&mut wayland_impl::WaylandActivation>
    where
        W: HasDisplayHandle + HasWindowHandle + ?Sized,
    {
        if !self.wayland_init_attempted
            && let Some(w) = win
        {
            self.wayland_init_attempted = true;
            self.wayland = wayland_impl::WaylandActivation::try_from_window(w);
        }
        self.wayland.as_mut()
    }

    /// Requests a new `xdg_activation_v1` token from the currently focused Wayland surface
    /// before launching or activating a companion window. Returns `None` on X11/Windows/headless.
    pub fn request_activation_token<W>(
        &mut self,
        win: Option<&W>,
        app_id: Option<&str>,
    ) -> Option<String>
    where
        W: HasDisplayHandle + HasWindowHandle + ?Sized,
    {
        #[cfg(all(
            unix,
            not(any(
                target_os = "macos",
                target_os = "android",
                target_os = "ios",
                target_os = "redox"
            ))
        ))]
        {
            self.ensure_wayland(win)
                .and_then(|wl| wl.request_token(app_id))
        }
        #[cfg(not(all(
            unix,
            not(any(
                target_os = "macos",
                target_os = "android",
                target_os = "ios",
                target_os = "redox"
            ))
        )))]
        {
            let _ = (win, app_id);
            None
        }
    }

    /// Applies a pending restore/raise request on the main GUI thread.
    ///
    /// Callers on `winit` may additionally invoke native `set_visible`/`set_minimized`/`focus_window`
    /// before or after calling this helper.
    pub fn restore_and_focus<W>(
        &mut self,
        ctx: &egui::Context,
        win: Option<&W>,
        activation_token: Option<String>,
    ) where
        W: HasDisplayHandle + HasWindowHandle + ?Sized,
    {
        #[cfg(all(
            unix,
            not(any(
                target_os = "macos",
                target_os = "android",
                target_os = "ios",
                target_os = "redox"
            ))
        ))]
        if let Some(token) = activation_token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            && let Some(activator) = self.ensure_wayland(win)
        {
            activator.activate(token);
        }
        #[cfg(not(all(
            unix,
            not(any(
                target_os = "macos",
                target_os = "android",
                target_os = "ios",
                target_os = "redox"
            ))
        )))]
        let _ = win;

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
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{
        self, XdgActivationTokenV1,
    };
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    #[derive(Default)]
    struct WaylandState {
        pending_token: Option<String>,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for WaylandState {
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

    impl Dispatch<XdgActivationV1, ()> for WaylandState {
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

    impl Dispatch<XdgActivationTokenV1, ()> for WaylandState {
        fn event(
            state: &mut Self,
            _proxy: &XdgActivationTokenV1,
            event: <XdgActivationTokenV1 as Proxy>::Event,
            _data: &(),
            _conn: &Connection,
            _qhandle: &QueueHandle<Self>,
        ) {
            if let xdg_activation_token_v1::Event::Done { token } = event
                && !token.trim().is_empty()
            {
                state.pending_token = Some(token);
            }
        }
    }

    pub struct WaylandActivation {
        conn: Connection,
        xdg_activation: XdgActivationV1,
        wl_surface: WlSurface,
        queue: EventQueue<WaylandState>,
    }

    impl WaylandActivation {
        pub fn try_from_window<W>(win: &W) -> Option<Self>
        where
            W: HasDisplayHandle + HasWindowHandle + ?Sized,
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

            // SAFETY: `win` lives on the main GUI event-loop thread for the lifetime of the app
            // window, outliving this guest `Connection`.
            let backend = unsafe { Backend::from_foreign_display(wd.display.as_ptr().cast()) };
            let conn = Connection::from_backend(backend);
            let Ok((globals, mut queue)) = globals::registry_queue_init::<WaylandState>(&conn)
            else {
                return None;
            };
            let Ok(xdg_activation) =
                globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ())
            else {
                return None;
            };
            let mut state = WaylandState::default();
            let _ = queue.roundtrip(&mut state);

            // SAFETY: `ww.surface` is the live `wl_surface` owned by the host window.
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
                queue,
            })
        }

        pub fn request_token(&mut self, app_id: Option<&str>) -> Option<String> {
            let mut state = WaylandState::default();
            let token_proxy = self
                .xdg_activation
                .get_activation_token(&self.queue.handle(), ());
            token_proxy.set_surface(&self.wl_surface);
            if let Some(id) = app_id.map(str::trim).filter(|s| !s.is_empty()) {
                token_proxy.set_app_id(id.to_owned());
            }
            token_proxy.commit();
            let _ = self.queue.roundtrip(&mut state);
            token_proxy.destroy();
            let _ = self.conn.flush();
            state.pending_token
        }

        pub fn activate(&self, token: &str) {
            self.xdg_activation
                .activate(token.to_owned(), &self.wl_surface);
            let _ = self.conn.flush();
        }
    }

    impl Drop for WaylandActivation {
        fn drop(&mut self) {
            self.xdg_activation.destroy();
            let _ = self.conn.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::{DisplayHandle, HandleError, WindowHandle};

    struct DummyWindow;

    impl HasDisplayHandle for DummyWindow {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    impl HasWindowHandle for DummyWindow {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    #[test]
    fn request_token_returns_none_without_window_or_wayland() {
        let mut helper = WindowFocusHelper::new();
        assert_eq!(
            helper.request_activation_token::<DummyWindow>(None, None),
            None
        );
        let dummy = DummyWindow;
        assert_eq!(
            helper.request_activation_token(Some(&dummy), Some("test.app")),
            None
        );
    }

    #[test]
    fn sync_attention_clears_pending_flag_when_focused() {
        let mut helper = WindowFocusHelper::new();
        let ctx = egui::Context::default();
        helper.restore_and_focus::<DummyWindow>(&ctx, None, None);
        assert!(helper.clear_attention_on_focus);

        let raw = egui::RawInput {
            focused: true,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |_ui| {});
        out.textures_delta.clear();
        helper.sync_attention_state(&ctx);
        assert!(!helper.clear_attention_on_focus);
    }
}
