//! The shapes every usage endpoint produces before anything is stored: one model call
//! as a [`TelemetryMessage`] (ADR 0006), with its [`TokenCounts`].

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::Money;
use utoipa::ToSchema;

pub use tokencontroller_core::TokenCounts;

/// Token counts by kind, as the OpenAPI document shows [`TokenCounts`].
#[derive(Debug, Clone, Copy, Default, ToSchema)]
#[schema(as = TokenCounts)]
pub struct TokenCountsSchema {
    #[schema(default = 0)]
    pub input: u64,
    #[schema(default = 0)]
    pub output: u64,
    #[schema(default = 0)]
    pub cache_write: u64,
    #[schema(default = 0)]
    pub cache_read: u64,
}

/// The agent harnesses telemetry arrives from. Token entries from the
/// endpoint or a CSV file may name any other agent harness as free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TelemetryHarness {
    ClaudeCode,
    CodexCli,
    GeminiCli,
    CopilotCli,
    Cursor,
}

impl TelemetryHarness {
    /// The name stored as the token entry's agent harness.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::CodexCli => "codex-cli",
            Self::GeminiCli => "gemini-cli",
            Self::CopilotCli => "copilot-cli",
            Self::Cursor => "cursor",
        }
    }
}

/// One way an agent named the person behind a record: the attribute and
/// its value, such as `user.email` and `mara@kestrel.example`. The person
/// of a message is the member whose email or other address is the first
/// of these values, ignoring case (`ingest::store`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonId {
    pub attribute: String,
    pub value: String,
}

impl PersonId {
    #[must_use]
    pub fn new(attribute: &str, value: &str) -> Self {
        Self {
            attribute: attribute.to_owned(),
            value: value.to_owned(),
        }
    }
}

/// One model call seen through telemetry, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryMessage {
    pub harness: TelemetryHarness,
    /// The provider the agent reported for the call, read from the route it
    /// names, such as `aws_bedrock` for `anthropic.provider = bedrock`.
    /// Never guessed from the model's name.
    pub provider: Option<String>,
    /// The agent harness's session ID; joins telemetry to token entries.
    pub session_id: String,
    /// The ID of this model call within the session, unique per session.
    pub message_id: String,
    pub model: String,
    pub occurred_at: OffsetDateTime,
    pub tokens: TokenCounts,
    /// The cost the agent harness reported for this call, if any.
    pub reported_cost: Option<Money>,
    /// Who made the call, as the harness names them: every identity
    /// attribute it sent, in the order the person is looked up (see
    /// [`PersonId`]).
    pub person_ids: Vec<PersonId>,
    /// The repository, such as `github.com/acme/storefront`, if reported.
    pub repository: Option<String>,
    /// Resource and event attributes, by name, that may become tags. Only
    /// names on the organization's tag list are kept later.
    pub attributes: std::collections::BTreeMap<String, String>,
}

/// One record of an agent that is no model call, seen through telemetry,
/// before it is stored as an activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryActivity {
    pub harness: TelemetryHarness,
    /// The record's name, such as `claude_code.tool_result`.
    pub kind: String,
    pub session_id: Option<String>,
    pub occurred_at: OffsetDateTime,
    /// Who it was, as the harness names them, in the order the person is
    /// looked up.
    pub person_ids: Vec<PersonId>,
    /// Everything else, by name, as text. Never content text.
    pub attributes: std::collections::BTreeMap<String, String>,
}
