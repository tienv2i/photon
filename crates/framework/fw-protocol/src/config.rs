//! Domain-agnostic appearance, I/O mode, and quick-action sequence primitives shared across
//! Viewer, Manager, and Editor protocols while preserving backward-compatible `config.json`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_scale_pct() -> u16 {
    100
}

/// Persisted theme selector shared across Photon applications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

/// Persisted UI font family preference shared across Photon applications.
///
/// Includes serde aliases for legacy Viewer/Manager/Editor `config.json` variants
/// (`builtin_noto_sans`, `system_default`) so upgrades deserialize without migration friction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFontChoice {
    #[default]
    #[serde(alias = "builtin_noto_sans")]
    BuiltinNoto,
    #[serde(alias = "system_default")]
    SystemUi,
    CustomFile,
    BuiltinSans,
    Cantarell,
    NotoSans,
    SegoeUi,
    DejaVuSans,
    Monospace,
}

/// Canvas / stroke anti-aliasing mode shared across Photon applications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigAntiAliasingMode {
    Off,
    #[default]
    Smooth,
    HighQuality,
}

/// Adaptive volume I/O policy mode shared by Viewer & Manager storage pipelines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IoModeSetting {
    #[default]
    Auto,
    Fast,
    Conservative,
    Manual,
}

impl IoModeSetting {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fast => "fast",
            Self::Conservative => "conservative",
            Self::Manual => "manual",
        }
    }
}

/// Common durable appearance fields shared across Viewer, Manager, and Editor configs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CommonAppearanceConfig {
    #[serde(default = "default_scale_pct")]
    pub ui_scale_pct: u16,
    #[serde(default = "default_scale_pct")]
    pub font_scale_pct: u16,
    #[serde(default)]
    pub font_choice: ConfigFontChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_font_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_mono_font_path: Option<String>,
    #[serde(default)]
    pub use_svg_icons: bool,
    #[serde(default = "default_true")]
    pub hardware_acceleration: bool,
    #[serde(default)]
    pub anti_aliasing: ConfigAntiAliasingMode,
}

impl Default for CommonAppearanceConfig {
    fn default() -> Self {
        Self {
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: ConfigFontChoice::BuiltinNoto,
            custom_font_path: None,
            custom_mono_font_path: None,
            use_svg_icons: false,
            hardware_acceleration: true,
            anti_aliasing: ConfigAntiAliasingMode::Smooth,
        }
    }
}

impl CommonAppearanceConfig {
    pub fn sanitized(mut self) -> Self {
        self.ui_scale_pct = self.ui_scale_pct.clamp(50, 400);
        self.font_scale_pct = self.font_scale_pct.clamp(50, 400);
        self.custom_font_path = self
            .custom_font_path
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.custom_mono_font_path = self
            .custom_mono_font_path
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
    }
}

/// Structural classification of a quick-action toolbar entry for sequence sanitization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickSlotKind {
    Action,
    Separator,
    Spring,
}

/// Sanitize a toolbar `(active, pinned)` pair:
/// - deduplicates regular actions in order
/// - collapses adjacent separators and strips leading separators
/// - collapses leading/trailing/adjacent flexible springs
/// - drops non-pinnable spacers and duplicates from `pinned`
pub fn sanitize_quick_actions<T: Copy + PartialEq>(
    active: Vec<T>,
    pinned: Vec<T>,
    kind_of: impl Fn(T) -> QuickSlotKind,
) -> (Vec<T>, Vec<T>) {
    let mut seen_separator_in_run = false;
    let mut dedup: Vec<T> = Vec::with_capacity(active.len());
    for id in active {
        match kind_of(id) {
            QuickSlotKind::Spring => {
                if dedup.is_empty()
                    || dedup
                        .last()
                        .is_some_and(|&prev| kind_of(prev) == QuickSlotKind::Spring)
                {
                    continue;
                }
                seen_separator_in_run = false;
                dedup.push(id);
            }
            QuickSlotKind::Separator => {
                if seen_separator_in_run {
                    continue;
                }
                seen_separator_in_run = true;
                dedup.push(id);
            }
            QuickSlotKind::Action => {
                seen_separator_in_run = false;
                if !dedup.contains(&id) {
                    dedup.push(id);
                }
            }
        }
    }
    while dedup
        .last()
        .is_some_and(|&last| kind_of(last) == QuickSlotKind::Spring)
    {
        dedup.pop();
    }
    while dedup
        .first()
        .is_some_and(|&first| kind_of(first) == QuickSlotKind::Separator)
    {
        dedup.remove(0);
    }

    let mut dedup_pin = Vec::with_capacity(pinned.len());
    for id in pinned {
        if kind_of(id) == QuickSlotKind::Action && !dedup_pin.contains(&id) {
            dedup_pin.push(id);
        }
    }
    (dedup, dedup_pin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_font_variants_deserialize_with_aliases() {
        let a: ConfigFontChoice = serde_json::from_str("\"builtin_noto_sans\"").unwrap();
        let b: ConfigFontChoice = serde_json::from_str("\"system_default\"").unwrap();
        assert_eq!(a, ConfigFontChoice::BuiltinNoto);
        assert_eq!(b, ConfigFontChoice::SystemUi);
    }

    #[test]
    fn sanitize_quick_actions_collapses_springs_separators_and_pins() {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        enum Item {
            A,
            B,
            Sep,
            Spr,
        }
        let kind = |it| match it {
            Item::Sep => QuickSlotKind::Separator,
            Item::Spr => QuickSlotKind::Spring,
            _ => QuickSlotKind::Action,
        };
        let (act, pin) = sanitize_quick_actions(
            vec![
                Item::Spr,
                Item::Sep,
                Item::A,
                Item::Sep,
                Item::Sep,
                Item::Spr,
                Item::Spr,
                Item::B,
                Item::A,
                Item::Spr,
            ],
            vec![Item::Sep, Item::Spr, Item::A, Item::A, Item::B],
            kind,
        );
        assert_eq!(act, vec![Item::A, Item::Sep, Item::Spr, Item::B]);
        assert_eq!(pin, vec![Item::A, Item::B]);
    }
}
