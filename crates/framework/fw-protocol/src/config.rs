//! Domain-agnostic appearance, I/O mode, and quick-action sequence primitives shared across
//! Viewer, Manager, and Editor protocols while preserving backward-compatible `config.json`.

use std::borrow::Cow;
use std::fmt;

use schemars::JsonSchema;
use serde::de::{self, value::StrDeserializer};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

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

/// Startup window sizing behavior for workspace apps (Manager, Editor).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartupWindowMode {
    /// Restore last window size and maximized state from `ui_state.json`.
    #[default]
    LastState,
    /// Always open the window maximized.
    Maximize,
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

/// Prefix used for serialized plugin quick-action slot identifiers (`"plugin:<plugin_id>:<action_id>"`).
pub const PLUGIN_QUICK_SLOT_PREFIX: &str = "plugin:";

/// Parsed plugin quick-action slot identifier (`"plugin:<plugin_id>:<action_id>"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QuickSlotToken {
    pub plugin_id: String,
    pub action_id: String,
}

impl QuickSlotToken {
    pub fn new(plugin_id: impl Into<String>, action_id: impl Into<String>) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            action_id: action_id.into(),
        }
    }

    /// Parse `"plugin:<plugin_id>:<action_id>"` requiring non-empty plugin and action IDs.
    pub fn parse(raw: &str) -> Option<Self> {
        let rest = raw.strip_prefix(PLUGIN_QUICK_SLOT_PREFIX)?;
        let (plugin_id, action_id) = rest.split_once(':')?;
        if plugin_id.trim().is_empty()
            || action_id.trim().is_empty()
            || plugin_id.contains(char::is_whitespace)
        {
            return None;
        }
        Some(Self {
            plugin_id: plugin_id.to_owned(),
            action_id: action_id.to_owned(),
        })
    }

    pub fn format_id(plugin_id: &str, action_id: &str) -> String {
        format!("{PLUGIN_QUICK_SLOT_PREFIX}{plugin_id}:{action_id}")
    }

    pub fn to_token_string(&self) -> String {
        Self::format_id(&self.plugin_id, &self.action_id)
    }
}

impl fmt::Display for QuickSlotToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{PLUGIN_QUICK_SLOT_PREFIX}{}:{}",
            self.plugin_id, self.action_id
        )
    }
}

impl Serialize for QuickSlotToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_token_string())
    }
}

impl<'de> Deserialize<'de> for QuickSlotToken {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            de::Error::custom(format!(
                "invalid plugin quick-slot token '{raw}' (expected 'plugin:<plugin_id>:<action_id>')"
            ))
        })
    }
}

impl JsonSchema for QuickSlotToken {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("QuickSlotToken")
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        String::json_schema(generator)
    }
}

/// Extensible quick-action slot ID combining an app's built-in snake_case enum (`B`) with
/// declarative plugin quick actions serialized as `"plugin:<plugin_id>:<action_id>"`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExtensibleQuickActionId<B> {
    Builtin(B),
    Plugin(QuickSlotToken),
}

impl<B> ExtensibleQuickActionId<B> {
    pub fn plugin(plugin_id: impl Into<String>, action_id: impl Into<String>) -> Self {
        Self::Plugin(QuickSlotToken::new(plugin_id, action_id))
    }

    pub fn parse_plugin(raw: &str) -> Option<Self> {
        QuickSlotToken::parse(raw).map(Self::Plugin)
    }

    pub fn is_plugin(&self) -> bool {
        matches!(self, Self::Plugin(_))
    }

    pub fn as_builtin(&self) -> Option<&B> {
        match self {
            Self::Builtin(b) => Some(b),
            Self::Plugin(_) => None,
        }
    }

    pub fn as_plugin(&self) -> Option<&QuickSlotToken> {
        match self {
            Self::Builtin(_) => None,
            Self::Plugin(tok) => Some(tok),
        }
    }

    pub fn slot_kind(&self, builtin_kind: impl FnOnce(&B) -> QuickSlotKind) -> QuickSlotKind {
        match self {
            Self::Builtin(b) => builtin_kind(b),
            Self::Plugin(_) => QuickSlotKind::Action,
        }
    }
}

impl<B> From<B> for ExtensibleQuickActionId<B> {
    fn from(value: B) -> Self {
        Self::Builtin(value)
    }
}

impl<B: Serialize> Serialize for ExtensibleQuickActionId<B> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Builtin(builtin) => builtin.serialize(serializer),
            Self::Plugin(token) => token.serialize(serializer),
        }
    }
}

impl<'de, B: Deserialize<'de>> Deserialize<'de> for ExtensibleQuickActionId<B> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        if raw.starts_with(PLUGIN_QUICK_SLOT_PREFIX) {
            let token = QuickSlotToken::parse(&raw).ok_or_else(|| {
                de::Error::custom(format!(
                    "invalid plugin quick-slot token '{raw}' (expected 'plugin:<plugin_id>:<action_id>')"
                ))
            })?;
            return Ok(Self::Plugin(token));
        }
        B::deserialize(StrDeserializer::<D::Error>::new(&raw)).map(Self::Builtin)
    }
}

impl<B: JsonSchema> JsonSchema for ExtensibleQuickActionId<B> {
    fn schema_name() -> Cow<'static, str> {
        Cow::Owned(format!("ExtensibleQuickActionId_{}", B::schema_name()))
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let builtin_schema = generator.subschema_for::<B>();
        let plugin_schema = generator.subschema_for::<QuickSlotToken>();
        schemars::json_schema!({
            "anyOf": [builtin_schema, plugin_schema]
        })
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
/// - collapses adjacent separators and strips leading/trailing separators
/// - preserves a leading spring (pushing all quick actions right), while collapsing
///   adjacent and trailing flexible springs
/// - drops non-pinnable spacers and duplicates from `pinned`
pub fn sanitize_quick_actions<T: Clone + PartialEq>(
    active: Vec<T>,
    pinned: Vec<T>,
    kind_of: impl Fn(T) -> QuickSlotKind,
) -> (Vec<T>, Vec<T>) {
    let mut seen_separator_in_run = false;
    let mut dedup: Vec<T> = Vec::with_capacity(active.len());
    for id in active {
        match kind_of(id.clone()) {
            QuickSlotKind::Spring => {
                if dedup
                    .last()
                    .is_some_and(|prev| kind_of(prev.clone()) == QuickSlotKind::Spring)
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
    while dedup.last().is_some_and(|last| {
        matches!(
            kind_of(last.clone()),
            QuickSlotKind::Spring | QuickSlotKind::Separator
        )
    }) {
        dedup.pop();
    }
    while dedup
        .first()
        .is_some_and(|first| kind_of(first.clone()) == QuickSlotKind::Separator)
    {
        dedup.remove(0);
    }

    let mut dedup_pin = Vec::with_capacity(pinned.len());
    for id in pinned {
        if kind_of(id.clone()) == QuickSlotKind::Action && !dedup_pin.contains(&id) {
            dedup_pin.push(id);
        }
    }
    (dedup, dedup_pin)
}

/// Sanitize an [`ExtensibleQuickActionId`] `(active, pinned)` pair, treating all plugin slots as
/// [`QuickSlotKind::Action`].
pub fn sanitize_extensible_quick_actions<B: Clone + PartialEq>(
    active: Vec<ExtensibleQuickActionId<B>>,
    pinned: Vec<ExtensibleQuickActionId<B>>,
    builtin_kind: impl Fn(&B) -> QuickSlotKind,
) -> (
    Vec<ExtensibleQuickActionId<B>>,
    Vec<ExtensibleQuickActionId<B>>,
) {
    sanitize_quick_actions(active, pinned, |id| id.slot_kind(&builtin_kind))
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
        assert_eq!(
            act,
            vec![Item::Spr, Item::Sep, Item::A, Item::Sep, Item::Spr, Item::B]
        );
        assert_eq!(pin, vec![Item::A, Item::B]);

        // Leading separator followed by spring strips only the leading separator and is idempotent.
        let (sep_spr, _) = sanitize_quick_actions(
            vec![Item::Sep, Item::Spr, Item::Spr, Item::A, Item::B],
            vec![],
            kind,
        );
        assert_eq!(sep_spr, vec![Item::Spr, Item::A, Item::B]);
        let (sep_spr_again, _) = sanitize_quick_actions(sep_spr.clone(), vec![], kind);
        assert_eq!(sep_spr_again, sep_spr);

        // First separator between groups followed by spring preserves both.
        let (mid_sep_spr, _) =
            sanitize_quick_actions(vec![Item::A, Item::Sep, Item::Spr, Item::B], vec![], kind);
        assert_eq!(mid_sep_spr, vec![Item::A, Item::Sep, Item::Spr, Item::B]);

        // Empty strip with only spacers collapses cleanly.
        let (only_spacers, _) =
            sanitize_quick_actions(vec![Item::Spr, Item::Sep, Item::Spr], vec![], kind);
        assert!(only_spacers.is_empty());
    }

    #[test]
    fn extensible_quick_action_id_preserves_builtin_serde_and_plugin_roundtrip() {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        enum BuiltinSlot {
            OpenFile,
            Separator,
            Spring,
        }

        let builtin: ExtensibleQuickActionId<BuiltinSlot> = BuiltinSlot::OpenFile.into();
        assert_eq!(serde_json::to_string(&builtin).unwrap(), "\"open_file\"");
        let decoded_builtin: ExtensibleQuickActionId<BuiltinSlot> =
            serde_json::from_str("\"open_file\"").unwrap();
        assert_eq!(decoded_builtin, builtin);

        let plugin_slot = ExtensibleQuickActionId::<BuiltinSlot>::plugin(
            "org.photon.ocr-translate",
            "toggle_ocr",
        );
        let plugin_json = serde_json::to_string(&plugin_slot).unwrap();
        assert_eq!(
            plugin_json,
            "\"plugin:org.photon.ocr-translate:toggle_ocr\""
        );
        let decoded_plugin: ExtensibleQuickActionId<BuiltinSlot> =
            serde_json::from_str(&plugin_json).unwrap();
        assert_eq!(decoded_plugin, plugin_slot);

        assert!(
            serde_json::from_str::<ExtensibleQuickActionId<BuiltinSlot>>(
                "\"plugin:missing_action\""
            )
            .is_err()
        );

        let active = vec![
            ExtensibleQuickActionId::Builtin(BuiltinSlot::Separator),
            builtin.clone(),
            plugin_slot.clone(),
            plugin_slot.clone(),
            ExtensibleQuickActionId::Builtin(BuiltinSlot::Spring),
        ];
        let pinned = vec![
            ExtensibleQuickActionId::Builtin(BuiltinSlot::Separator),
            plugin_slot.clone(),
            plugin_slot.clone(),
            builtin.clone(),
        ];
        let (clean_active, clean_pinned) = sanitize_quick_actions(active, pinned, |id| match id {
            ExtensibleQuickActionId::Builtin(BuiltinSlot::Spring) => QuickSlotKind::Spring,
            ExtensibleQuickActionId::Builtin(BuiltinSlot::Separator) => QuickSlotKind::Separator,
            _ => QuickSlotKind::Action,
        });
        assert_eq!(clean_active, vec![builtin.clone(), plugin_slot.clone()]);
        assert_eq!(clean_pinned, vec![plugin_slot, builtin]);

        let schema = schemars::schema_for!(ExtensibleQuickActionId<BuiltinSlot>);
        assert!(serde_json::to_string(&schema).unwrap().contains("anyOf"));
    }
}
