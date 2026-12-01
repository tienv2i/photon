//! Cross-desktop DPI, UI Scale, and Font Scale normalization for GNOME (Wayland & X11),
//! KDE Plasma, and Windows — specifically preventing double scaling on GNOME Wayland/X11.

use std::process::{Command, Stdio};

use egui::Context;
use serde::{Deserialize, Serialize};

pub const UI_SCALE_PCT_MIN: u16 = 50;
pub const UI_SCALE_PCT_MAX: u16 = 250;
pub const FONT_SCALE_PCT_MIN: u16 = 75;
pub const FONT_SCALE_PCT_MAX: u16 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopEnvironment {
    Gnome,
    KdePlasma,
    Windows,
    Other,
}

impl DesktopEnvironment {
    pub fn detect() -> Self {
        if cfg!(target_os = "windows") {
            return Self::Windows;
        }
        let raw = format!(
            "{} {}",
            std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            std::env::var("DESKTOP_SESSION").unwrap_or_default()
        )
        .to_ascii_lowercase();
        if raw.contains("gnome") || raw.contains("ubuntu") || raw.contains("budgie") {
            Self::Gnome
        } else if raw.contains("kde") || raw.contains("plasma") {
            Self::KdePlasma
        } else {
            Self::Other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gnome => "gnome",
            Self::KdePlasma => "kde_plasma",
            Self::Windows => "windows",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowBackend {
    Wayland,
    X11,
    Windows,
    Unknown,
}

impl WindowBackend {
    pub fn detect() -> Self {
        if cfg!(target_os = "windows") {
            return Self::Windows;
        }
        if let Ok(forced) = std::env::var("WINIT_UNIX_BACKEND") {
            if forced.eq_ignore_ascii_case("x11") {
                return Self::X11;
            }
            if forced.eq_ignore_ascii_case("wayland") {
                return Self::Wayland;
            }
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            Self::Wayland
        } else if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
            Self::X11
        } else {
            Self::Unknown
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
            Self::Windows => "windows",
            Self::Unknown => "unknown",
        }
    }
}

/// Snapshot of host environment hints collected once when the GUI initializes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformDpiProbe {
    pub desktop: DesktopEnvironment,
    pub backend: WindowBackend,
    pub gnome_text_scaling_factor: Option<f32>,
    pub xft_dpi: Option<f32>,
    pub gdk_scale_env: Option<f32>,
}

impl PlatformDpiProbe {
    /// Inspect environment variables and (only on GNOME Wayland) GNOME's `text-scaling-factor`.
    /// Never spawns threads or mutates process environment variables.
    pub fn detect_host() -> Self {
        let desktop = DesktopEnvironment::detect();
        let backend = WindowBackend::detect();
        let gdk_scale_env = std::env::var("GDK_SCALE")
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0);

        let gnome_text_scaling_factor = if cfg!(target_os = "linux")
            && desktop == DesktopEnvironment::Gnome
            && backend == WindowBackend::Wayland
        {
            query_gnome_text_scaling_factor()
        } else {
            None
        };

        Self {
            desktop,
            backend,
            gnome_text_scaling_factor,
            xft_dpi: None,
            gdk_scale_env,
        }
    }
}

fn query_gnome_text_scaling_factor() -> Option<f32> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "text-scaling-factor"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let val = text.trim().parse::<f32>().ok()?;
    (val.is_finite() && (0.5..=3.0).contains(&val)).then_some(val)
}

/// Resolved orthogonal scale factors for the current viewport and typography.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScaleState {
    pub desktop: DesktopEnvironment,
    pub backend: WindowBackend,
    /// Native compositor/OS scale (`window.scale_factor()`).
    pub native_pixels_per_point: f32,
    /// User-configured UI scale (`1.0` = 100%), applied via `egui::Context::set_zoom_factor`.
    pub user_ui_scale: f32,
    /// OS accessibility text multiplier NOT already baked into `native_pixels_per_point`.
    pub os_text_scale: f32,
    /// User-configured font scale (`1.0` = 100%).
    pub user_font_scale: f32,
    /// Final `egui` zoom factor (`== user_ui_scale`, never multiplied by `native_pixels_per_point`!).
    pub effective_zoom_factor: f32,
    /// Resulting physical pixels per logical UI point (`native_pixels_per_point * effective_zoom_factor`).
    pub effective_pixels_per_point: f32,
    /// Resulting multiplier applied to base typography token sizes (`os_text_scale * user_font_scale`).
    pub effective_font_scale: f32,
    /// True whenever an environment/X11/GDK double-scaling hazard was detected and neutralized.
    pub double_scale_prevented: bool,
}

/// Pure, deterministic DPI & anti-double-scale resolver.
///
/// Key invariants:
/// 1. `egui-winit` computes `pixels_per_point = ctx.zoom_factor() * window.scale_factor()`.
///    Therefore `effective_zoom_factor` MUST equal `user_ui_scale` alone — NEVER `native_ppp * user_ui_scale`
///    and NEVER multiplied by `GDK_SCALE` or `Xft.dpi / 96`.
/// 2. On X11 (GNOME X11 / Xwayland / KDE X11) and Windows, `window.scale_factor()` ALREADY folds
///    `Xft.dpi` (`Gdk/WindowScalingFactor * text-scaling-factor`) or Win32 Per-Monitor v2 DPI.
///    Thus `os_text_scale` is strictly `1.0` on X11 and Windows.
/// 3. On GNOME Wayland, `wp_fractional_scale_v1` reports monitor scale only, excluding GNOME's
///    accessibility `text-scaling-factor`. We apply `gnome_text_scaling_factor` to `os_text_scale`
///    ONLY when `backend == Wayland` AND `native_ppp` hasn't already absorbed `xft_dpi / 96`.
pub fn resolve_scale_state(
    probe: &PlatformDpiProbe,
    native_pixels_per_point: Option<f32>,
    ui_scale_pct: u16,
    font_scale_pct: u16,
) -> ScaleState {
    let native_ppp = native_pixels_per_point
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0)
        .clamp(0.5, 8.0);

    let clamped_ui_pct = ui_scale_pct.clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX);
    let clamped_font_pct = font_scale_pct.clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX);

    let user_ui_scale = f32::from(clamped_ui_pct) / 100.0;
    let user_font_scale = f32::from(clamped_font_pct) / 100.0;

    let mut double_scale_prevented = false;

    // Neutralize GDK_SCALE if set alongside non-1.0 native scale
    if probe.gdk_scale_env.is_some_and(|g| (g - 1.0).abs() > 0.01)
        && (native_ppp - 1.0).abs() > 0.01
    {
        double_scale_prevented = true;
    }

    let os_text_scale = match (probe.desktop, probe.backend) {
        (DesktopEnvironment::Gnome, WindowBackend::Wayland) => {
            if let Some(t) = probe.gnome_text_scaling_factor {
                let t = t.clamp(0.75, 2.0);
                // Guard: if Xft.dpi matches native_ppp and equals t, native_ppp already absorbed it.
                let already_in_native = probe.xft_dpi.is_some_and(|dpi| {
                    let xft_scale = dpi / 96.0;
                    (xft_scale - native_ppp).abs() < 0.03 && (t - native_ppp).abs() < 0.03
                });
                if already_in_native && (t - 1.0).abs() > 0.01 {
                    double_scale_prevented = true;
                    1.0
                } else {
                    t
                }
            } else {
                1.0
            }
        }
        (DesktopEnvironment::Gnome, WindowBackend::X11) => {
            if probe
                .gnome_text_scaling_factor
                .is_some_and(|t| (t - 1.0).abs() > 0.01)
            {
                double_scale_prevented = true;
            }
            1.0
        }
        _ => 1.0,
    };

    let effective_zoom_factor = user_ui_scale;
    let effective_pixels_per_point = native_ppp * effective_zoom_factor;
    let effective_font_scale = (os_text_scale * user_font_scale).clamp(0.65, 2.50);

    ScaleState {
        desktop: probe.desktop,
        backend: probe.backend,
        native_pixels_per_point: native_ppp,
        user_ui_scale,
        os_text_scale,
        user_font_scale,
        effective_zoom_factor,
        effective_pixels_per_point,
        effective_font_scale,
        double_scale_prevented,
    }
}

/// Stateful helper that synchronizes `ctx.set_zoom_factor(...)` without redundant repaints.
pub struct DpiController {
    probe: PlatformDpiProbe,
    last_applied_zoom_milli: Option<i32>,
    latest: ScaleState,
}

impl DpiController {
    pub fn new(probe: PlatformDpiProbe) -> Self {
        let latest = resolve_scale_state(&probe, Some(1.0), 100, 100);
        Self {
            probe,
            last_applied_zoom_milli: None,
            latest,
        }
    }

    pub fn detect_host() -> Self {
        Self::new(PlatformDpiProbe::detect_host())
    }

    pub fn probe(&self) -> &PlatformDpiProbe {
        &self.probe
    }

    pub fn state(&self) -> &ScaleState {
        &self.latest
    }

    /// Reconcile `egui` zoom factor for the current frame and return the resolved [`ScaleState`].
    pub fn sync(&mut self, ctx: &Context, ui_scale_pct: u16, font_scale_pct: u16) -> &ScaleState {
        let native_ppp = ctx.native_pixels_per_point();
        self.latest = resolve_scale_state(&self.probe, native_ppp, ui_scale_pct, font_scale_pct);
        let zoom_milli = (self.latest.effective_zoom_factor * 1000.0).round() as i32;
        if self.last_applied_zoom_milli != Some(zoom_milli)
            || (ctx.zoom_factor() - self.latest.effective_zoom_factor).abs() > 1e-3
        {
            ctx.set_zoom_factor(self.latest.effective_zoom_factor);
            self.last_applied_zoom_milli = Some(zoom_milli);
        }
        &self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnome_wayland_200_pct_with_gdk_scale_does_not_double_scale() {
        let probe = PlatformDpiProbe {
            desktop: DesktopEnvironment::Gnome,
            backend: WindowBackend::Wayland,
            gnome_text_scaling_factor: Some(1.0),
            xft_dpi: Some(192.0),
            gdk_scale_env: Some(2.0),
        };
        let state = resolve_scale_state(&probe, Some(2.0), 100, 100);
        assert!((state.effective_zoom_factor - 1.0).abs() < 1e-5);
        assert!((state.effective_pixels_per_point - 2.0).abs() < 1e-5);
        assert!((state.effective_font_scale - 1.0).abs() < 1e-5);
        assert!(state.double_scale_prevented);
    }

    #[test]
    fn gnome_x11_200_pct_plus_large_text_does_not_double_scale_fonts() {
        // On GNOME X11, Xft.dpi = 96 * 2 * 1.25 = 240 -> winit reports native_ppp = 2.5.
        // `text-scaling-factor = 1.25` must NOT be applied a second time!
        let probe = PlatformDpiProbe {
            desktop: DesktopEnvironment::Gnome,
            backend: WindowBackend::X11,
            gnome_text_scaling_factor: Some(1.25),
            xft_dpi: Some(240.0),
            gdk_scale_env: None,
        };
        let state = resolve_scale_state(&probe, Some(2.5), 100, 100);
        assert!((state.os_text_scale - 1.0).abs() < 1e-5);
        assert!((state.effective_pixels_per_point - 2.5).abs() < 1e-5);
        assert!((state.effective_font_scale - 1.0).abs() < 1e-5);
        assert!(state.double_scale_prevented);
    }

    #[test]
    fn gnome_wayland_large_text_applies_to_font_scale_only() {
        let probe = PlatformDpiProbe {
            desktop: DesktopEnvironment::Gnome,
            backend: WindowBackend::Wayland,
            gnome_text_scaling_factor: Some(1.25),
            xft_dpi: Some(120.0),
            gdk_scale_env: None,
        };
        let state = resolve_scale_state(&probe, Some(1.0), 100, 100);
        assert!((state.effective_pixels_per_point - 1.0).abs() < 1e-5);
        assert!((state.os_text_scale - 1.25).abs() < 1e-5);
        assert!((state.effective_font_scale - 1.25).abs() < 1e-5);
        assert!(!state.double_scale_prevented);
    }

    #[test]
    fn kde_plasma_and_windows_multi_monitor_scale_cleanly_without_drift() {
        let kde_probe = PlatformDpiProbe {
            desktop: DesktopEnvironment::KdePlasma,
            backend: WindowBackend::Wayland,
            gnome_text_scaling_factor: None,
            xft_dpi: None,
            gdk_scale_env: None,
        };
        let s_kde = resolve_scale_state(&kde_probe, Some(1.5), 120, 110);
        assert!((s_kde.effective_zoom_factor - 1.2).abs() < 1e-5);
        assert!((s_kde.effective_pixels_per_point - 1.8).abs() < 1e-5);
        assert!((s_kde.effective_font_scale - 1.1).abs() < 1e-5);

        let win_probe = PlatformDpiProbe {
            desktop: DesktopEnvironment::Windows,
            backend: WindowBackend::Windows,
            gnome_text_scaling_factor: None,
            xft_dpi: None,
            gdk_scale_env: None,
        };
        let s_mon1 = resolve_scale_state(&win_probe, Some(1.5), 100, 100);
        let s_mon2 = resolve_scale_state(&win_probe, Some(1.25), 100, 100);
        assert!((s_mon1.effective_pixels_per_point - 1.5).abs() < 1e-5);
        assert!((s_mon2.effective_pixels_per_point - 1.25).abs() < 1e-5);
        assert!((s_mon2.effective_zoom_factor - 1.0).abs() < 1e-5);
    }
}
