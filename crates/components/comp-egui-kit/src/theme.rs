//! Studio neutral color tokens, design tokens, and `egui` Dark/Light/System theme controller.
//!
//! Adapted from Photon's neutral photo-studio palette so dark/light surfaces never cast
//! unintended color tints onto displayed photographs.

use std::collections::BTreeMap;

use egui::style::{Selection, WidgetVisuals, Widgets};
use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Stroke, Style, TextStyle, Theme,
    ThemePreference, Vec2, Visuals,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub const fn to_egui_preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Dark => ThemePreference::Dark,
            Self::Light => ThemePreference::Light,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntiAliasingMode {
    Off,
    #[default]
    Smooth,
    HighQuality,
}

impl AntiAliasingMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Smooth, Self::HighQuality];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Smooth => "Smooth",
            Self::HighQuality => "High Quality",
        }
    }

    pub const fn texture_filter(self) -> egui::TextureFilter {
        match self {
            Self::Off => egui::TextureFilter::Nearest,
            Self::Smooth | Self::HighQuality => egui::TextureFilter::Linear,
        }
    }
}

/// Apply live tessellation feathering (UI vector anti-aliasing) cleanly on `ctx`.
pub fn apply_anti_aliasing(ctx: &Context, mode: AntiAliasingMode) {
    let want_feather = mode != AntiAliasingMode::Off;
    let want_size = match mode {
        AntiAliasingMode::Off => 0.0_f32,
        AntiAliasingMode::Smooth => 1.0,
        AntiAliasingMode::HighQuality => 1.5,
    };
    let needs_update = ctx.options(|opts| {
        opts.tessellation_options.feathering != want_feather
            || (opts.tessellation_options.feathering_size_in_pixels - want_size).abs() > 0.01
    });
    if needs_update {
        ctx.options_mut(|opts| {
            opts.tessellation_options.feathering = want_feather;
            opts.tessellation_options.feathering_size_in_pixels = want_size;
        });
    }
}

/// Canonical layout, spacing, corner-radius, and base typography tokens (logical points).
pub struct DesignTokens;

impl DesignTokens {
    pub const RADIUS_SM: u8 = 5;
    pub const RADIUS_MD: u8 = 8;
    pub const RADIUS_LG: u8 = 10;

    pub const SPACE_XS: f32 = 4.0;
    pub const SPACE_SM: f32 = 8.0;
    pub const SPACE_MD: f32 = 12.0;

    pub const TOOLBAR_HEIGHT: f32 = 36.0;
    pub const CONTROL_HEIGHT: f32 = 28.0;
    pub const STATUSBAR_HEIGHT: f32 = 24.0;

    pub const TEXT_TITLE: f32 = 14.0;
    pub const TEXT_BODY: f32 = 12.5;
    pub const TEXT_CONTROL: f32 = 12.0;
    pub const TEXT_CAPTION: f32 = 11.0;
    pub const TEXT_MONO: f32 = 12.0;

    pub const MIN_FONT_PX: f32 = 8.0;
    pub const MAX_FONT_PX: f32 = 42.0;

    pub fn scaled_font(base_px: f32, font_scale: f32) -> f32 {
        (base_px * font_scale).clamp(Self::MIN_FONT_PX, Self::MAX_FONT_PX)
    }
}

/// Neutral studio palette for Dark and Light modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteTokens {
    pub bg_app: Color32,
    pub bg_canvas: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub bg_hover: Color32,
    pub bg_pressed: Color32,
    pub bg_selected: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
}

impl PaletteTokens {
    pub const DARK: Self = Self {
        bg_app: Color32::from_rgb(0x14, 0x16, 0x19),
        bg_canvas: Color32::from_rgb(0x10, 0x12, 0x14),
        bg_surface: Color32::from_rgb(0x1b, 0x1e, 0x23),
        bg_elevated: Color32::from_rgb(0x24, 0x28, 0x30),
        bg_hover: Color32::from_rgb(0x2c, 0x31, 0x3b),
        bg_pressed: Color32::from_rgb(0x35, 0x3b, 0x47),
        bg_selected: Color32::from_rgb(0x22, 0x36, 0x4d),
        border: Color32::from_rgb(0x2a, 0x2e, 0x36),
        border_strong: Color32::from_rgb(0x3a, 0x40, 0x4c),
        text_primary: Color32::from_rgb(0xe8, 0xec, 0xf2),
        text_secondary: Color32::from_rgb(0xb4, 0xbc, 0xc8),
        text_muted: Color32::from_rgb(0x7a, 0x82, 0x90),
        accent: Color32::from_rgb(0x3b, 0x82, 0xf6),
        accent_hover: Color32::from_rgb(0x60, 0xa5, 0xfa),
        accent_text: Color32::WHITE,
        danger: Color32::from_rgb(0xef, 0x44, 0x44),
        success: Color32::from_rgb(0x22, 0xc5, 0x5e),
        warning: Color32::from_rgb(0xf5, 0x9e, 0x0b),
    };

    pub const LIGHT: Self = Self {
        bg_app: Color32::from_rgb(0xf3, 0xf4, 0xf6),
        bg_canvas: Color32::from_rgb(0xe4, 0xe7, 0xec),
        bg_surface: Color32::from_rgb(0xff, 0xff, 0xff),
        bg_elevated: Color32::from_rgb(0xf8, 0xf9, 0xfb),
        bg_hover: Color32::from_rgb(0xed, 0xef, 0xf3),
        bg_pressed: Color32::from_rgb(0xe2, 0xe5, 0xeb),
        bg_selected: Color32::from_rgb(0xdb, 0xea, 0xfe),
        border: Color32::from_rgb(0xdb, 0xe0, 0xe8),
        border_strong: Color32::from_rgb(0xc2, 0xc9, 0xd6),
        text_primary: Color32::from_rgb(0x18, 0x1c, 0x22),
        text_secondary: Color32::from_rgb(0x4b, 0x55, 0x63),
        text_muted: Color32::from_rgb(0x6b, 0x72, 0x80),
        accent: Color32::from_rgb(0x25, 0x63, 0xeb),
        accent_hover: Color32::from_rgb(0x1d, 0x4e, 0xd8),
        accent_text: Color32::WHITE,
        danger: Color32::from_rgb(0xdc, 0x26, 0x26),
        success: Color32::from_rgb(0x16, 0xa3, 0x4a),
        warning: Color32::from_rgb(0xd9, 0x77, 0x06),
    };

    pub const fn for_egui_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self::DARK,
            Theme::Light => Self::LIGHT,
        }
    }

    /// Root framebuffer clear color (`bg_app`) for non-viewport apps whose outer wrappers and
    /// card gutters stay transparent over the application backdrop.
    pub fn app_clear_color(visuals: &egui::Visuals) -> [f32; 4] {
        let p = if visuals.dark_mode {
            Self::DARK
        } else {
            Self::LIGHT
        };
        p.bg_app.to_normalized_gamma_f32()
    }
}

pub fn active_palette(ctx: &Context) -> PaletteTokens {
    PaletteTokens::for_egui_theme(ctx.theme())
}

fn build_visuals(theme: Theme, p: PaletteTokens) -> Visuals {
    let mut visuals = match theme {
        Theme::Dark => Visuals::dark(),
        Theme::Light => Visuals::light(),
    };
    let cr_sm = CornerRadius::same(DesignTokens::RADIUS_SM);
    let cr_md = CornerRadius::same(DesignTokens::RADIUS_MD);

    visuals.override_text_color = None;
    visuals.panel_fill = p.bg_surface;
    visuals.window_fill = p.bg_surface;
    visuals.extreme_bg_color = p.bg_canvas;
    visuals.faint_bg_color = p.bg_elevated;
    visuals.window_stroke = Stroke::new(1.0, p.border_strong);
    visuals.window_corner_radius = cr_md;
    visuals.menu_corner_radius = cr_md;
    visuals.selection = Selection {
        bg_fill: p.accent,
        stroke: Stroke::new(1.0, p.accent_text),
    };
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;

    visuals.widgets = Widgets {
        noninteractive: WidgetVisuals {
            bg_fill: p.bg_surface,
            weak_bg_fill: p.bg_surface,
            bg_stroke: Stroke::new(1.0, p.border),
            corner_radius: cr_sm,
            fg_stroke: Stroke::new(1.0, p.text_primary),
            expansion: 0.0,
        },
        inactive: WidgetVisuals {
            bg_fill: p.bg_elevated,
            weak_bg_fill: p.bg_elevated,
            bg_stroke: Stroke::new(1.0, p.border),
            corner_radius: cr_sm,
            fg_stroke: Stroke::new(1.0, p.text_primary),
            expansion: 0.0,
        },
        hovered: WidgetVisuals {
            bg_fill: p.bg_hover,
            weak_bg_fill: p.bg_hover,
            bg_stroke: Stroke::new(1.0, p.border_strong),
            corner_radius: cr_sm,
            fg_stroke: Stroke::new(1.0, p.text_primary),
            expansion: 0.0,
        },
        active: WidgetVisuals {
            bg_fill: p.bg_pressed,
            weak_bg_fill: p.bg_pressed,
            bg_stroke: Stroke::new(1.0, p.accent),
            corner_radius: cr_sm,
            fg_stroke: Stroke::new(1.0, p.text_primary),
            expansion: 0.0,
        },
        open: WidgetVisuals {
            bg_fill: p.bg_selected,
            weak_bg_fill: p.bg_selected,
            bg_stroke: Stroke::new(1.0, p.accent),
            corner_radius: cr_sm,
            fg_stroke: Stroke::new(1.0, p.text_primary),
            expansion: 0.0,
        },
    };
    visuals
}

fn build_style(theme: Theme, effective_font_scale: f32, primary_family: &FontFamily) -> Style {
    let mut style = Style {
        visuals: build_visuals(theme, PaletteTokens::for_egui_theme(theme)),
        ..Style::default()
    };

    // Static UI labels must NOT behave like selectable text (prevents spurious I-beam cursors
    // on non-editable UI labels and prevents labels from stealing clicks/drags from parent rows).
    style.interaction.selectable_labels = false;

    style.spacing.item_spacing = Vec2::new(DesignTokens::SPACE_SM, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.interact_size = Vec2::new(36.0, DesignTokens::CONTROL_HEIGHT);

    let mut text_styles = BTreeMap::new();
    text_styles.insert(
        TextStyle::Heading,
        FontId::new(
            DesignTokens::scaled_font(DesignTokens::TEXT_TITLE, effective_font_scale),
            primary_family.clone(),
        ),
    );
    text_styles.insert(
        TextStyle::Body,
        FontId::new(
            DesignTokens::scaled_font(DesignTokens::TEXT_BODY, effective_font_scale),
            primary_family.clone(),
        ),
    );
    text_styles.insert(
        TextStyle::Button,
        FontId::new(
            DesignTokens::scaled_font(DesignTokens::TEXT_CONTROL, effective_font_scale),
            primary_family.clone(),
        ),
    );
    text_styles.insert(
        TextStyle::Small,
        FontId::new(
            DesignTokens::scaled_font(DesignTokens::TEXT_CAPTION, effective_font_scale),
            primary_family.clone(),
        ),
    );
    text_styles.insert(
        TextStyle::Monospace,
        FontId::new(
            DesignTokens::scaled_font(DesignTokens::TEXT_MONO, effective_font_scale),
            FontFamily::Monospace,
        ),
    );
    style.text_styles = text_styles;
    style
}

/// Dirty-checked controller applying theme preference and non-accumulating scaled text styles.
#[derive(Default)]
pub struct ThemeController {
    applied_key: Option<(ThemeMode, i32, FontFamily)>,
    update_count: u64,
}

impl ThemeController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_count(&self) -> u64 {
        self.update_count
    }

    pub fn sync(
        &mut self,
        ctx: &Context,
        mode: ThemeMode,
        effective_font_scale: f32,
        primary_family: &FontFamily,
    ) {
        let scale_milli = (effective_font_scale * 1000.0).round() as i32;
        let key = (mode, scale_milli, primary_family.clone());
        if self.applied_key.as_ref() == Some(&key) {
            return;
        }

        ctx.set_style_of(
            Theme::Dark,
            build_style(Theme::Dark, effective_font_scale, primary_family),
        );
        ctx.set_style_of(
            Theme::Light,
            build_style(Theme::Light, effective_font_scale, primary_family),
        );
        ctx.set_theme(mode.to_egui_preference());

        self.applied_key = Some(key);
        self.update_count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_controller_is_idempotent_and_never_accumulates_font_scale() {
        let ctx = Context::default();
        let mut tc = ThemeController::new();
        for _ in 0..20 {
            tc.sync(&ctx, ThemeMode::Dark, 1.5, &FontFamily::Proportional);
        }
        assert_eq!(tc.update_count(), 1);

        let body_px = ctx.style_of(Theme::Dark).text_styles[&TextStyle::Button].size;
        assert!((body_px - 18.0).abs() < 1e-4);

        tc.sync(&ctx, ThemeMode::Light, 1.0, &FontFamily::Proportional);
        assert_eq!(tc.update_count(), 2);
        assert_eq!(ctx.theme(), Theme::Light);
        assert!(
            (ctx.style_of(Theme::Light).text_styles[&TextStyle::Button].size - 12.0).abs() < 1e-4
        );

        apply_anti_aliasing(&ctx, AntiAliasingMode::Off);
        assert!(!ctx.options(|o| o.tessellation_options.feathering));
        apply_anti_aliasing(&ctx, AntiAliasingMode::HighQuality);
        assert!(ctx.options(|o| o.tessellation_options.feathering));
    }
}
