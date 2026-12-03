//! Domain-agnostic command envelope, response, error, and UI text protocol
//! shared across framework runtimes, IPC servers, CLI/MCP adapters, and apps.

pub mod config;
pub mod plugin;

pub use config::{
    CommonAppearanceConfig, ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode,
    ExtensibleQuickActionId, IoModeSetting, PLUGIN_QUICK_SLOT_PREFIX, QuickSlotKind,
    QuickSlotToken, StartupWindowMode, sanitize_extensible_quick_actions, sanitize_quick_actions,
};

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Wire protocol version. Independent from application semantic version.
pub const PROTOCOL_VERSION: u32 = 1;

pub const ERR_REVISION_CONFLICT: &str = "revision_conflict";
pub const ERR_UNSUPPORTED_PROTOCOL: &str = "unsupported_protocol";
pub const ERR_UNSUPPORTED: &str = "unsupported";
pub const ERR_NOT_READY: &str = "not_ready";
pub const ERR_TARGET_UNAVAILABLE: &str = "target_unavailable";
pub const ERR_TIMEOUT: &str = "timeout";
pub const ERR_SHUTTING_DOWN: &str = "shutting_down";
pub const ERR_INVALID_REQUEST: &str = "invalid_request";
pub const ERR_BARRIER_UNMET: &str = "barrier_unmet";

fn default_protocol() -> u32 {
    PROTOCOL_VERSION
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Origin adapter submitting a command envelope.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Gui,
    #[default]
    Cli,
    Mcp,
    Automation,
    Replay,
}

/// Minimal metadata trait implemented by each application's `Command` enum so
/// framework journals, replay, and runtime tracing remain domain-independent.
pub trait ProtocolCommand: Clone + Serialize {
    /// Stable snake_case command name for logs, events, and journal records.
    fn command_name(&self) -> &str;

    /// Paths referenced by this command for sanitized journal indexing.
    fn journal_paths(&self) -> Vec<&str> {
        Vec::new()
    }

    /// Whether this command is safe to re-execute during deterministic sandbox replay.
    /// Commands such as `quit` or external OS launches should return `false`.
    fn is_replayable(&self) -> bool {
        true
    }
}

/// A command envelope. `id` is echoed in the response, recorded in the journal,
/// and propagated into `tracing` spans for end-to-end correlation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope<C> {
    pub id: String,
    #[serde(default = "default_protocol")]
    pub protocol: u32,
    #[serde(default)]
    pub source: ClientKind,
    /// Optional optimistic concurrency check. If provided and != current state revision,
    /// the gateway rejects the command with `revision_conflict`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    /// Optional idempotency key deduplicated by `CoreRuntime` within its bounded window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub command: C,
}

impl<C> Envelope<C> {
    pub fn new(id: impl Into<String>, source: ClientKind, command: C) -> Self {
        Self {
            id: id.into(),
            protocol: PROTOCOL_VERSION,
            source,
            expected_revision: None,
            idempotency_key: None,
            command,
        }
    }

    pub fn with_expected_revision(mut self, revision: u64) -> Self {
        self.expected_revision = Some(revision);
        self
    }

    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }
}

/// Outcome of submitting an `Envelope` to the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandResponse {
    pub id: String,
    pub ok: bool,
    pub status: CommandStatus,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub deduplicated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
}

impl CommandResponse {
    pub fn completed(id: impl Into<String>, revision: u64) -> Self {
        Self {
            id: id.into(),
            ok: true,
            status: CommandStatus::Completed,
            revision,
            deduplicated: false,
            task_id: None,
            message: None,
            ui: None,
            data: None,
            error: None,
        }
    }

    pub fn accepted(id: impl Into<String>, revision: u64, task_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: true,
            status: CommandStatus::Accepted,
            revision,
            deduplicated: false,
            task_id: Some(task_id.into()),
            message: None,
            ui: None,
            data: None,
            error: None,
        }
    }

    pub fn failed(id: impl Into<String>, revision: u64, error: ProtocolError) -> Self {
        let message = Some(error.message.clone());
        Self {
            id: id.into(),
            ok: false,
            status: CommandStatus::Failed,
            revision,
            deduplicated: false,
            task_id: None,
            message,
            ui: error.ui.clone(),
            data: None,
            error: Some(error),
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Completed,
    Accepted,
    Failed,
}

/// Translatable message emitted by Core without pulling i18n dependencies into Core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UiText {
    pub code: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, String>,
}

impl UiText {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            args: BTreeMap::new(),
        }
    }

    pub fn with(
        code: impl Into<String>,
        args: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self {
            code: code.into(),
            args: args
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    pub fn empty() -> Self {
        Self::new("")
    }

    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
    }

    /// Mechanical English fallback for journals, tracing logs, and headless CLI.
    pub fn english(&self) -> String {
        if self.code.is_empty() {
            return String::new();
        }
        let mut out = self.code.replace(['_', '-'], " ");
        if !self.args.is_empty() {
            let formatted: Vec<String> =
                self.args.iter().map(|(k, v)| format!("{k}={v}")).collect();
            out.push_str(": ");
            out.push_str(&formatted.join(", "));
        }
        out
    }
}

/// Structured command/query/debug rejection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiText>,
}

impl ProtocolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            ui: None,
        }
    }

    pub fn line(code: impl Into<String>, ui: UiText) -> Self {
        let message = ui.english();
        Self {
            code: code.into(),
            message,
            ui: Some(ui),
        }
    }

    pub fn with_line(code: impl Into<String>, message: impl Into<String>, ui: UiText) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            ui: Some(ui),
        }
    }
}

/// Companion application selection policy shared across Photon suite app configs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompanionAppMode {
    /// Launch the companion Photon suite executable (`photon-image-viewer`, `photon-image-editor`,
    /// or `photon-image-manager`) matching the active Dev/Prod profile.
    #[default]
    PhotonBuiltIn,
    /// Delegate to the host operating system's default application (`xdg-open`, `explorer.exe`, `open`).
    SystemDefault,
    /// Launch a user-configured custom executable or command line (`{path}` placeholder optional).
    Custom,
}

impl CompanionAppMode {
    pub const ALL: [Self; 3] = [Self::PhotonBuiltIn, Self::SystemDefault, Self::Custom];

    pub const fn as_index(self) -> usize {
        match self {
            Self::PhotonBuiltIn => 0,
            Self::SystemDefault => 1,
            Self::Custom => 2,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::SystemDefault,
            2 => Self::Custom,
            _ => Self::PhotonBuiltIn,
        }
    }
}

/// Persistent configuration for launching a companion app (Viewer, Editor, or File/Image Manager).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CompanionAppSpec {
    pub mode: CompanionAppMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_command: Option<String>,
}

impl CompanionAppSpec {
    pub fn sanitized(mut self) -> Self {
        self.custom_command = self
            .custom_command
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum DummyCmd {
        Increment { by: i64 },
        Quit,
    }

    impl ProtocolCommand for DummyCmd {
        fn command_name(&self) -> &str {
            match self {
                Self::Increment { .. } => "increment",
                Self::Quit => "quit",
            }
        }

        fn is_replayable(&self) -> bool {
            !matches!(self, Self::Quit)
        }
    }

    #[test]
    fn envelope_and_response_roundtrip_json() {
        let env = Envelope::new("req-1", ClientKind::Cli, DummyCmd::Increment { by: 3 })
            .with_expected_revision(7)
            .with_idempotency_key("idem-1");
        let json = serde_json::to_string(&env).unwrap();
        let decoded: Envelope<DummyCmd> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, env);
        assert!(decoded.command.is_replayable());
        assert!(!DummyCmd::Quit.is_replayable());

        let resp = CommandResponse::completed("req-1", 8).with_message("done");
        let resp_json = serde_json::to_string(&resp).unwrap();
        assert!(!resp_json.contains("deduplicated"));
        let decoded_resp: CommandResponse = serde_json::from_str(&resp_json).unwrap();
        assert_eq!(decoded_resp, resp);
    }

    #[test]
    fn ui_text_formats_english_deterministically() {
        let text = UiText::with("image_loaded", [("width", "640"), ("height", "480")]);
        assert_eq!(text.english(), "image loaded: height=480, width=640");
        let schema = schemars::schema_for!(Envelope<DummyCmd>);
        assert!(serde_json::to_string(&schema).unwrap().contains("DummyCmd"));
    }
}
