//! Messages: one model call each, the unit cost is measured in (source
//! record 1).
//!
//! A message carries its person, provider, model, token counts by kind and
//! time, plus the signals and session facts around it. Never prompts. A
//! reported cost may be stored as a fact; it is never the figure.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::money::Money;
use crate::tags::Tags;
use crate::tokens::TokenCounts;

/// An identifier that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an identifier: use 1 to 200 characters without spaces at either end")]
pub struct IdError(pub String);

macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Reads the identifier as the agent harness wrote it.
            ///
            /// # Errors
            ///
            /// [`IdError`] if it is empty, longer than 200 characters, or
            /// starts or ends with a space.
            pub fn new(id: &str) -> Result<Self, IdError> {
                if id.is_empty() || id.trim() != id || id.chars().count() > 200 {
                    Err(IdError(id.to_owned()))
                } else {
                    Ok(Self(id.to_owned()))
                }
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;

            fn try_from(id: String) -> Result<Self, Self::Error> {
                Self::new(&id)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(
    /// The session ID an agent harness gives a session.
    SessionId
);
text_id!(
    /// The message ID an agent harness gives one model call.
    MessageId
);

/// A model and, when the sender knows it, the provider that charges for
/// it, such as `anthropic` and `claude-sonnet-4-5`. The provider is never
/// guessed from the model's name (ADR 0028). A model written with its
/// provider in front, such as `anthropic/claude-sonnet-4-5`, is the same
/// model.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "StoredModelRef")]
pub struct ModelRef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub model: String,
}

/// A model as the log keeps it, read through [`ModelRef::new`] so entries
/// taken in before the provider was dropped from the name price too.
#[derive(Deserialize)]
struct StoredModelRef {
    #[serde(default)]
    provider: Option<String>,
    model: String,
}

impl From<StoredModelRef> for ModelRef {
    fn from(stored: StoredModelRef) -> Self {
        match stored.provider {
            Some(provider) => Self::new(&provider, &stored.model),
            None => Self::unreported(&stored.model),
        }
    }
}

/// `LiteLLM`'s route prefixes, which it puts in front of a model to say
/// which provider it calls (`bedrock/anthropic.claude-sonnet-5`), and our
/// name of that provider, as `scripts/prices/update.py` maps them.
pub const LITELLM_ROUTES: [(&str, &str); 9] = [
    ("anthropic", "anthropic"),
    ("openai", "openai"),
    ("gemini", "google"),
    ("vertex_ai", "gcp_vertex"),
    ("bedrock", "aws_bedrock"),
    ("bedrock_converse", "aws_bedrock"),
    ("azure", "azure_foundry"),
    ("azure_ai", "azure_foundry"),
    ("github_copilot", "github"),
];

/// `LiteLLM`'s Bedrock routes name the API after the provider prefix too:
/// `bedrock/converse/<model>`, `bedrock/invoke/<model>`.
const BEDROCK_APIS: [&str; 2] = ["converse/", "invoke/"];

/// The provider a `LiteLLM` route prefix names and the model behind it,
/// such as `aws_bedrock` and `us.anthropic.claude-sonnet-5` for
/// `bedrock/us.anthropic.claude-sonnet-5`. `None` for a name without one.
#[must_use]
pub fn litellm_route(model: &str) -> Option<(&'static str, &str)> {
    let (route, rest) = model.split_once('/')?;
    let (_, provider) = LITELLM_ROUTES.iter().find(|(name, _)| *name == route)?;
    let rest = if *provider == "aws_bedrock" {
        BEDROCK_APIS
            .iter()
            .find_map(|api| rest.strip_prefix(api))
            .unwrap_or(rest)
    } else {
        rest
    };
    Some((*provider, rest)).filter(|(_, rest)| !rest.is_empty())
}

impl ModelRef {
    /// A model with the provider that charges for it.
    #[must_use]
    pub fn new(provider: &str, model: &str) -> Self {
        let model = model
            .strip_prefix(provider)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|rest| !rest.is_empty())
            .unwrap_or(model);
        Self {
            provider: Some(provider.to_owned()),
            model: model.to_owned(),
        }
    }

    /// A model as `LiteLLM` reports it: a known route in front of the name
    /// (`bedrock/us.anthropic.claude-sonnet-5`) is the model behind it,
    /// under the provider the route names, when the sender reported that
    /// provider or none. The route is `LiteLLM`'s own word for who served
    /// the call, not a guess from the model's name (ADR 0028), so only a
    /// `LiteLLM` sender's names are read this way: an `OpenRouter` name
    /// such as `anthropic/claude-sonnet-5` is a model of its own.
    #[must_use]
    pub fn from_litellm(provider: Option<&str>, model: &str) -> Self {
        match (provider, litellm_route(model)) {
            (None, Some((routed, rest))) => Self::new(routed, rest),
            (Some(provider), Some((routed, rest))) if provider == routed => {
                Self::new(provider, rest)
            }
            (Some(provider), _) => Self::new(provider, model),
            (None, None) => Self::unreported(model),
        }
    }

    /// A model whose provider the sender did not report.
    #[must_use]
    pub fn unreported(model: &str) -> Self {
        Self {
            provider: None,
            model: model.to_owned(),
        }
    }

    /// The same model under another provider, such as the provider of the
    /// message's contract.
    #[must_use]
    pub fn under(&self, provider: &str) -> Self {
        Self::new(provider, &self.model)
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.provider {
            Some(provider) => write!(f, "{provider}/{}", self.model),
            None => f.write_str(&self.model),
        }
    }
}

/// Signals around a message. Signals are not tags: a rule turns them into a
/// split. Prompts never leave the machine; only keys found in them do.
///
/// Signals are an open list (ADR 0028). A name this version has no field
/// for is kept in [`Signals::other`] as it was recorded, so a log written
/// by a later version still reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Signals {
    pub branch: Option<String>,
    pub working_directory: Option<String>,
    /// The repository, such as `kestrel/storefront`.
    pub repository: Option<String>,
    /// The pull request number.
    pub pull_request: Option<u64>,
    pub pull_request_title: Option<String>,
    /// The type of the subagent that ran the session, if one did.
    pub subagent_type: Option<String>,
    /// Keys found in the prompts, such as `KD-1`, once per mention.
    pub prompt_keys: Vec<String>,
    /// Values from a config file in the repository, by name.
    pub config: BTreeMap<String, String>,
    /// Telemetry resource attributes, by name.
    pub resource: BTreeMap<String, String>,
    /// Every other signal, by name, as it was recorded.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// Facts about the session a message belongs to. All optional. A fact
/// this version does not know, written by a later one, is passed over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionFacts {
    pub turns: Option<u64>,
    pub tool_calls: Option<u64>,
    pub retries: Option<u64>,
    pub reruns: Option<u64>,
    pub duration_seconds: Option<u64>,
    pub subagents: Option<u64>,
    pub files_touched: Option<u64>,
    /// Where the result is, such as a pull request URL.
    pub result: Option<String>,
    /// A one-line summary of the work. Free text, never a prompt.
    pub summary: Option<String>,
}

/// One model call, as telemetry or a session file reports it. No text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub session_id: SessionId,
    pub message_id: MessageId,
    /// The person whose session it is: the holder of the key or the service
    /// token the agent ran with.
    pub person: crate::tags::TagValue,
    pub model: ModelRef,
    /// Token counts by kind. `None` when the source gave no counts: the
    /// message has no cost and shows as a count error, never as zero.
    #[serde(default)]
    pub tokens: Option<TokenCounts>,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The product the agent ran on, such as Claude Code.
    pub agent_harness: String,
    /// An optional label, such as `review bot`.
    #[serde(default)]
    pub agent_name: Option<String>,
    /// The agent's own cost figure, stored as a fact. Never the figure.
    #[serde(default)]
    pub reported_cost: Option<Money>,
    /// Tags sent with the message by whoever recorded it, such as
    /// `feature: KD-1`: the sender's own assignment. For each tag name they
    /// win over the organization's rules, and a `contract` among them is
    /// the message's contract unless someone sets one by hand.
    #[serde(default)]
    pub tags: Tags,
    #[serde(default)]
    pub signals: Signals,
    #[serde(default)]
    pub session: SessionFacts,
    /// The received record the message was read from, such as `rcv_…`,
    /// when a usage endpoint stored one (ADR 0028).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received: Option<String>,
}

/// The start of a message id a usage endpoint built because the source
/// gave the call no id of its own, such as Codex telemetry (ADR 0018).
pub const BUILT_ID_PREFIX: &str = "otel:";

/// The person of a telemetry message whose agent named no member. It is
/// nobody in particular: two messages on it may be anyone's.
pub const NO_PERSON: &str = "no person";

/// The resource signal that names who sent a message: the credential it
/// came with, such as `token:<id>` for an organization or service token or
/// `person:<email>` for a signed-in person. Only the service writes it; a
/// sender's own value is dropped. A side call on _no person_ follows its
/// session only from the same sender (ADR 0049).
pub const SENT_BY: &str = "sent_by";

/// The signal that names the region a model call ran in, such as
/// `europe-west1` on Vertex or `eu` for an Azure EU data zone deployment.
/// `OpenTelemetry`'s name for it, so a resource attribute and a token
/// entry's signal read the same.
pub const REGION_SIGNAL: &str = "cloud.region";

/// The signal that names the service tier that served a model call, such
/// as Anthropic's or `OpenAI`'s `batch`, `flex` or `fast`. A message of a
/// tier is priced only at that tier's rows ([`crate::price::priced_names`]).
pub const SERVICE_TIER_SIGNAL: &str = "service_tier";

/// The signal that names `OpenAI`'s background completion window, as the
/// request's `background_options.completion_window` gives it: `2h` or `8h`
/// is a discounted window, priced at that window's rows like a service
/// tier; `soonest` is the standard price.
pub const COMPLETION_WINDOW_SIGNAL: &str = "completion_window";

impl Message {
    /// The key a message is counted under: its session and message ids.
    #[must_use]
    pub fn key(&self) -> (SessionId, MessageId) {
        (self.session_id.clone(), self.message_id.clone())
    }

    /// Whether the message id was built by a usage endpoint, so another
    /// source of the same call cannot share it. Such a message stops
    /// counting once a message of another source is matched to it.
    #[must_use]
    pub fn has_built_id(&self) -> bool {
        self.message_id.as_str().starts_with(BUILT_ID_PREFIX)
    }

    /// Whether two messages come from the same agent: their harness names
    /// match, ignoring case and a `-cli` ending, since `tc` names Codex
    /// `codex` and its telemetry names it `codex-cli`.
    #[must_use]
    pub fn same_agent(&self, other: &Self) -> bool {
        fn agent(harness: &str) -> String {
            let lower = harness.trim().to_lowercase();
            lower
                .strip_suffix("-cli")
                .map_or_else(|| lower.clone(), str::to_owned)
        }
        agent(&self.agent_harness) == agent(&other.agent_harness)
    }

    /// The region the call ran in, when the sender said: the signal
    /// [`REGION_SIGNAL`] as a telemetry resource attribute or as a signal
    /// of its own. Prices of that region win where the table has them.
    #[must_use]
    pub fn region(&self) -> Option<&str> {
        self.signals
            .resource
            .get(REGION_SIGNAL)
            .map(String::as_str)
            .or_else(|| {
                self.signals
                    .other
                    .get(REGION_SIGNAL)
                    .and_then(serde_json::Value::as_str)
            })
            .map(str::trim)
            .filter(|region| !region.is_empty())
    }

    /// The service tier that served the call, when the sender said: the
    /// signal [`SERVICE_TIER_SIGNAL`], as sent. On a standard tier, or with
    /// none, a discounted completion window ([`COMPLETION_WINDOW_SIGNAL`],
    /// `2h` or `8h`) is the tier, as `OpenAI` bills it. Prices of that tier
    /// are the only ones that count for it.
    #[must_use]
    pub fn service_tier(&self) -> Option<&str> {
        let tier = self.signal(SERVICE_TIER_SIGNAL);
        if crate::price::tier_name(tier).is_some() {
            return tier;
        }
        self.signal(COMPLETION_WINDOW_SIGNAL)
            .filter(|window| crate::price::tier_name(Some(window)).is_some())
            .or(tier)
    }

    /// A signal by name: its text as sent, or the resource attribute.
    fn signal(&self, name: &str) -> Option<&str> {
        self.signals
            .other
            .get(name)
            .and_then(serde_json::Value::as_str)
            .or_else(|| self.signals.resource.get(name).map(String::as_str))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::money::Currency;
    use crate::tags::TagValue;
    use time::macros::datetime;

    fn message(id: &str) -> Message {
        Message {
            session_id: SessionId::new("s1").unwrap(),
            message_id: MessageId::new(id).unwrap(),
            person: TagValue::new("mara").unwrap(),
            model: ModelRef::new("anthropic", "claude-sonnet-4-5"),
            tokens: Some(TokenCounts::new().with(crate::tokens::TokenKind::INPUT, 10)),
            at: datetime!(2026-10-05 09:12 UTC),
            agent_harness: "claude-code".to_owned(),
            agent_name: None,
            reported_cost: None,
            tags: Tags::new(),
            signals: Signals::default(),
            session: SessionFacts::default(),
            received: None,
        }
    }

    #[test]
    fn the_service_tier_comes_from_a_signal_or_a_resource_attribute() {
        let mut sent = message("m1");
        assert_eq!(sent.service_tier(), None);
        sent.signals
            .resource
            .insert(SERVICE_TIER_SIGNAL.to_owned(), "flex".to_owned());
        assert_eq!(sent.service_tier(), Some("flex"));
        sent.signals
            .other
            .insert(SERVICE_TIER_SIGNAL.to_owned(), serde_json::json!("batch"));
        assert_eq!(sent.service_tier(), Some("batch"));
        sent.signals
            .other
            .insert(SERVICE_TIER_SIGNAL.to_owned(), serde_json::json!(2));
        assert_eq!(sent.service_tier(), Some("flex"));
    }

    #[test]
    fn a_litellm_route_in_front_of_the_model_names_its_provider() {
        let routed = |provider: Option<&str>, model: &str| {
            let model = ModelRef::from_litellm(provider, model);
            (model.provider, model.model)
        };
        let some = |provider: &str, model: &str| (Some(provider.to_owned()), model.to_owned());
        assert_eq!(
            routed(Some("aws_bedrock"), "bedrock/us.anthropic.claude-sonnet-5"),
            some("aws_bedrock", "us.anthropic.claude-sonnet-5")
        );
        assert_eq!(
            routed(None, "bedrock/converse/anthropic.claude-sonnet-5"),
            some("aws_bedrock", "anthropic.claude-sonnet-5")
        );
        assert_eq!(
            routed(None, "bedrock/invoke/anthropic.claude-sonnet-5"),
            some("aws_bedrock", "anthropic.claude-sonnet-5")
        );
        assert_eq!(
            routed(Some("gcp_vertex"), "vertex_ai/claude-sonnet-5"),
            some("gcp_vertex", "claude-sonnet-5")
        );
        assert_eq!(
            routed(None, "azure/gpt-6.2-sol"),
            some("azure_foundry", "gpt-6.2-sol")
        );
        assert_eq!(
            routed(None, "anthropic/claude-sonnet-5"),
            some("anthropic", "claude-sonnet-5")
        );
        // The provider the sender reported wins: another provider's route
        // stays part of the name, never a second provider.
        assert_eq!(
            routed(Some("anthropic"), "vertex_ai/claude-sonnet-5"),
            some("anthropic", "vertex_ai/claude-sonnet-5")
        );
        // A name without a known route, or with nothing behind it, is the
        // name as sent.
        assert_eq!(
            routed(None, "acme/mystery-1"),
            (None, "acme/mystery-1".to_owned())
        );
        assert_eq!(routed(None, "bedrock/"), (None, "bedrock/".to_owned()));
        assert_eq!(
            routed(None, "claude-sonnet-5"),
            (None, "claude-sonnet-5".to_owned())
        );
        assert_eq!(litellm_route("bedrock/invoke/"), None);
        assert_eq!(
            litellm_route("vertex_ai/converse/x"),
            Some(("gcp_vertex", "converse/x"))
        );
    }

    #[test]
    fn only_a_litellm_name_has_its_route_read() {
        // Any other sender's name keeps what is in front of it.
        assert_eq!(
            ModelRef::new("openrouter", "anthropic/claude-sonnet-5").model,
            "anthropic/claude-sonnet-5"
        );
        assert_eq!(
            ModelRef::new("aws_bedrock", "bedrock/anthropic.claude-sonnet-5").model,
            "bedrock/anthropic.claude-sonnet-5"
        );
        assert_eq!(
            ModelRef::new("anthropic", "anthropic/claude-sonnet-5").model,
            "claude-sonnet-5"
        );
    }

    #[test]
    fn a_discounted_completion_window_is_the_tier_of_a_standard_call() {
        let mut sent = message("m1");
        sent.signals
            .other
            .insert(COMPLETION_WINDOW_SIGNAL.to_owned(), serde_json::json!("8h"));
        assert_eq!(sent.service_tier(), Some("8h"));
        // OpenAI's standard tier names leave the window in charge.
        sent.signals
            .other
            .insert(SERVICE_TIER_SIGNAL.to_owned(), serde_json::json!("default"));
        assert_eq!(sent.service_tier(), Some("8h"));
        // The undiscounted window is the standard price: the tier as sent.
        sent.signals.other.insert(
            COMPLETION_WINDOW_SIGNAL.to_owned(),
            serde_json::json!("soonest"),
        );
        assert_eq!(sent.service_tier(), Some("default"));
        // A tier of its own wins over the window.
        sent.signals
            .other
            .insert(COMPLETION_WINDOW_SIGNAL.to_owned(), serde_json::json!("2h"));
        sent.signals
            .other
            .insert(SERVICE_TIER_SIGNAL.to_owned(), serde_json::json!("batch"));
        assert_eq!(sent.service_tier(), Some("batch"));
        // A window sent as a resource attribute counts too.
        let mut resource = message("m2");
        resource
            .signals
            .resource
            .insert(COMPLETION_WINDOW_SIGNAL.to_owned(), "2h".to_owned());
        assert_eq!(resource.service_tier(), Some("2h"));
    }

    #[test]
    fn the_region_comes_from_a_resource_attribute_or_a_signal() {
        let mut sent = message("m1");
        assert_eq!(sent.region(), None);
        sent.signals
            .other
            .insert(REGION_SIGNAL.to_owned(), serde_json::json!(" eu "));
        assert_eq!(sent.region(), Some("eu"));
        sent.signals
            .resource
            .insert(REGION_SIGNAL.to_owned(), "europe-west1".to_owned());
        assert_eq!(sent.region(), Some("europe-west1"));
        let mut blank = message("m2");
        blank
            .signals
            .other
            .insert(REGION_SIGNAL.to_owned(), serde_json::json!(""));
        assert_eq!(blank.region(), None);
        blank
            .signals
            .other
            .insert(REGION_SIGNAL.to_owned(), serde_json::json!(3));
        assert_eq!(blank.region(), None);
    }

    #[test]
    fn identifiers_are_short_trimmed_text() {
        assert_eq!(SessionId::new("abc-1").unwrap().as_str(), "abc-1");
        assert_eq!(MessageId::new("m").unwrap().to_string(), "m");
        assert!(SessionId::new(&"x".repeat(200)).is_ok());
        for bad in ["", " a", "a ", &"x".repeat(201)] {
            assert_eq!(SessionId::new(bad), Err(IdError(bad.to_owned())));
            assert!(MessageId::new(bad).is_err());
        }
        assert!(serde_json::from_str::<SessionId>(r#""""#).is_err());
        assert_eq!(
            serde_json::to_string(&MessageId::new("m1").unwrap()).unwrap(),
            r#""m1""#
        );
        assert_eq!(
            ModelRef::new("anthropic", "claude-opus-4-1").to_string(),
            "anthropic/claude-opus-4-1"
        );
    }

    #[test]
    fn a_model_written_with_its_provider_is_the_same_model() {
        let plain = ModelRef::new("anthropic", "claude-sonnet-4-5");
        assert_eq!(
            ModelRef::new("anthropic", "anthropic/claude-sonnet-4-5"),
            plain
        );
        // Another provider in front is part of the model's name, as routers write it.
        assert_eq!(
            ModelRef::new("openrouter", "anthropic/claude-sonnet-4-5").model,
            "anthropic/claude-sonnet-4-5"
        );
        assert_eq!(ModelRef::new("anthropic", "anthropic/").model, "anthropic/");
        let stored: ModelRef = serde_json::from_str(
            r#"{"provider":"anthropic","model":"anthropic/claude-sonnet-4-5"}"#,
        )
        .unwrap();
        assert_eq!(stored, plain);
        // A model with no provider stays without one; nothing is guessed.
        let unreported: ModelRef =
            serde_json::from_str(r#"{"model":"claude-sonnet-4-5"}"#).unwrap();
        assert_eq!(unreported, ModelRef::unreported("claude-sonnet-4-5"));
        assert_eq!(unreported.provider, None);
        assert_eq!(unreported.to_string(), "claude-sonnet-4-5");
        assert_eq!(
            serde_json::to_string(&unreported).unwrap(),
            r#"{"model":"claude-sonnet-4-5"}"#
        );
        assert_eq!(unreported.under("anthropic"), plain);
        assert_eq!(
            ModelRef::new("aws_bedrock", "x")
                .under("anthropic")
                .provider
                .as_deref(),
            Some("anthropic")
        );
    }

    #[test]
    fn a_message_id_built_by_an_endpoint_is_known_by_its_prefix() {
        assert!(message("otel:9461e8").has_built_id());
        assert!(!message("turn-1").has_built_id());
        assert!(!message("req_otel:1").has_built_id());
    }

    #[test]
    fn the_same_agent_ignores_case_and_a_cli_ending() {
        let named = |harness: &str| {
            let mut sent = message("m1");
            sent.agent_harness = harness.to_owned();
            sent
        };
        assert!(named("codex").same_agent(&named("codex-cli")));
        assert!(named("Codex-CLI").same_agent(&named(" codex")));
        assert!(named("claude-code").same_agent(&named("claude-code")));
        assert!(!named("codex-cli").same_agent(&named("copilot-cli")));
        assert!(!named("codex").same_agent(&named("copilot")));
        assert!(!named("cursor-cli-x").same_agent(&named("cursor")));
    }

    #[test]
    fn a_message_is_keyed_by_session_and_message_id() {
        let first = message("m1");
        let (session, id) = first.key();
        assert_eq!(session.as_str(), "s1");
        assert_eq!(id.as_str(), "m1");
        assert_ne!(message("m1").key(), message("m2").key());
    }

    #[test]
    fn messages_read_from_json_without_optional_parts() {
        let json = r#"{
            "session_id": "s1", "message_id": "m1", "person": "mara",
            "at": "2026-10-05T09:12:00Z", "agent_harness": "claude-code",
            "model": {"provider": "anthropic", "model": "claude-sonnet-4-5"},
            "tokens": {"input": 10, "output": 2}
        }"#;
        let read: Message = serde_json::from_str(json).unwrap();
        assert_eq!(read.at, datetime!(2026-10-05 09:12 UTC));
        assert_eq!(
            read.tokens
                .as_ref()
                .unwrap()
                .get(&crate::tokens::TokenKind::OUTPUT),
            2
        );
        assert_eq!(read.reported_cost, None);
        assert!(read.tags.is_empty());
        assert_eq!(read.signals, Signals::default());
        assert_eq!(read.session, SessionFacts::default());
        let again: Message = serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
        assert_eq!(again, read);
    }

    #[test]
    fn a_message_without_counts_reads_as_none_not_zero() {
        let json = r#"{
            "session_id": "s1", "message_id": "m1", "person": "mara",
            "at": "2026-10-05T09:12:00Z", "agent_harness": "claude-code",
            "model": {"provider": "anthropic", "model": "claude-sonnet-4-5"}
        }"#;
        let read: Message = serde_json::from_str(json).unwrap();
        assert_eq!(read.tokens, None);
    }

    #[test]
    fn signals_and_session_facts_keep_what_the_door_sent() {
        let json = r#"{
            "session_id": "s1", "message_id": "m1", "person": "mara",
            "at": "2026-10-05T09:12:00Z", "agent_harness": "claude-code",
            "model": {"provider": "anthropic", "model": "claude-sonnet-4-5"},
            "tokens": {"input": 10},
            "reported_cost": {"nanos": 5, "currency": "USD"},
            "tags": {"feature": "KD-1"},
            "signals": {"branch": "KD-1-fix", "prompt_keys": ["KD-1", "KD-2"],
                        "working_directory": "/w/shop", "pull_request": 7, "subagent_type": "review",
                        "config": {"project": "shop"}, "resource": {"service.name": "bot"}},
            "session": {"turns": 3, "result": "https://example.test/pr/1", "summary": "fixed it"}
        }"#;
        let read: Message = serde_json::from_str(json).unwrap();
        assert_eq!(
            read.reported_cost,
            Some(Money::from_nanos(5, Currency::USD))
        );
        assert_eq!(read.tags.get_str("feature").unwrap().as_str(), "KD-1");
        assert_eq!(read.signals.branch.as_deref(), Some("KD-1-fix"));
        assert_eq!(read.signals.working_directory.as_deref(), Some("/w/shop"));
        assert_eq!(read.signals.pull_request, Some(7));
        assert_eq!(read.signals.subagent_type.as_deref(), Some("review"));
        assert_eq!(read.signals.prompt_keys, vec!["KD-1", "KD-2"]);
        assert_eq!(read.signals.config.get("project").unwrap(), "shop");
        assert_eq!(read.signals.resource.get("service.name").unwrap(), "bot");
        assert_eq!(read.session.turns, Some(3));
        assert_eq!(read.session.summary.as_deref(), Some("fixed it"));
        assert!(read.signals.other.is_empty());
    }

    #[test]
    fn a_log_written_by_a_later_version_still_reads() {
        // Signals are open: a name with no field is kept as recorded and
        // written back the same way.
        let json = r#"{"branch": "main", "anthropic.provider": "claude.ai", "seats": 3}"#;
        let signals: Signals = serde_json::from_str(json).unwrap();
        assert_eq!(signals.branch.as_deref(), Some("main"));
        assert_eq!(
            signals.other.get("anthropic.provider"),
            Some(&serde_json::json!("claude.ai"))
        );
        assert_eq!(signals.other.get("seats"), Some(&serde_json::json!(3)));
        let again: Signals =
            serde_json::from_str(&serde_json::to_string(&signals).unwrap()).unwrap();
        assert_eq!(again, signals);
        assert_eq!(
            serde_json::to_string(&Signals::default()).unwrap(),
            r#"{"branch":null,"working_directory":null,"repository":null,"pull_request":null,"pull_request_title":null,"subagent_type":null,"prompt_keys":[],"config":{},"resource":{}}"#
        );
        // A session fact this version does not know is passed over.
        let facts: SessionFacts = serde_json::from_str(r#"{"turns": 2, "pauses": 4}"#).unwrap();
        assert_eq!(facts.turns, Some(2));
        // A message with no provider, a token kind beyond the four and
        // fields of a later version reads.
        let message: Message = serde_json::from_str(
            r#"{
                "session_id": "s1", "message_id": "m1", "person": "mara",
                "at": "2026-10-05T09:12:00Z", "agent_harness": "codex",
                "model": {"model": "gpt-5-codex"},
                "tokens": {"input": 10, "cache_write_1h": 4, "reasoning": 7},
                "received": "rcv_1",
                "signals": {"auth_type": "api_key"}
            }"#,
        )
        .unwrap();
        assert_eq!(message.model.provider, None);
        assert_eq!(message.received.as_deref(), Some("rcv_1"));
        assert!(
            !serde_json::to_string(&super::tests::message("m1"))
                .unwrap()
                .contains("received")
        );
        let tokens = message.tokens.unwrap();
        assert_eq!(tokens.get(&crate::tokens::TokenKind::CACHE_WRITE_1H), 4);
        assert_eq!(
            tokens.get(&crate::tokens::TokenKind::new("reasoning").unwrap()),
            7
        );
        assert_eq!(
            message.signals.other.get("auth_type"),
            Some(&serde_json::json!("api_key"))
        );
    }
}
