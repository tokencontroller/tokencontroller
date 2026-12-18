//! A token entry as the token entries endpoint and CSV import take it
//! (docs: Reference > Token entry schema), and the checks it must pass
//! before it becomes message events.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::{Currency, Money, TokenCounts};
use utoipa::ToSchema;

use crate::events::json::{Amount, TagsSchema};
use crate::integrations::decimal::{money_from_decimal, money_from_json_number};

/// The longest agent harness, agent name, model, key, session or message
/// id, tag name or tag value accepted.
pub const MAX_LABEL_LEN: usize = 200;

/// The longest summary accepted: a short report, never a transcript.
pub const MAX_SUMMARY_LEN: usize = 10_000;

/// The most messages one token entry may carry.
pub const MAX_MESSAGES: usize = 20_000;

/// The tag name Token Controller sets itself, from the token.
pub const PERSON_TAG: &str = "person";

/// The scale a split fraction is held at: `0.6` is 600 000 of 1 000 000.
pub const FRACTION_SCALE: u32 = 6;

/// The most signals one token entry may carry beyond the named ones.
pub const MAX_SIGNALS: usize = 200;

/// The longest signal value accepted, written as JSON: a value, never a
/// transcript.
pub const MAX_SIGNAL_LEN: usize = 10_000;

/// Token counts by kind as they arrive. Kinds are open names (ADR 0028):
/// the four every agent reports have their own fields, and any other kind,
/// such as `cache_write_1h` or `reasoning`, is sent by its name. A kind left
/// out has no tokens; an entry that sends no kind at all has no counts and
/// is a count error, never zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TokensInput {
    #[serde(default)]
    pub input: Option<u64>,
    #[serde(default)]
    pub output: Option<u64>,
    #[serde(default)]
    pub cache_read: Option<u64>,
    /// A cache write whose duration the agent did not say; priced as a
    /// 5-minute write. Send `cache_write_5m` and `cache_write_1h` where
    /// the agent tells them apart.
    #[serde(default)]
    pub cache_write: Option<u64>,
    /// Any other kind, by its name: `cache_write_5m`, `cache_write_1h`,
    /// `cache_write_30m`, `cache_write_12h`, `web_search`, or a kind the
    /// organization's price table has a row for. Any other name gets `400`.
    #[serde(flatten)]
    pub other: BTreeMap<String, u64>,
}

impl TokensInput {
    /// The counts, or `None` when no kind was sent.
    ///
    /// # Errors
    ///
    /// An [`EntryError`] for a kind name that cannot be one.
    pub fn counts(&self) -> Result<Option<TokenCounts>, EntryError> {
        let named = [
            (tokencontroller_core::TokenKind::INPUT, self.input),
            (tokencontroller_core::TokenKind::OUTPUT, self.output),
            (tokencontroller_core::TokenKind::CACHE_READ, self.cache_read),
            (
                tokencontroller_core::TokenKind::CACHE_WRITE,
                self.cache_write,
            ),
        ];
        if named.iter().all(|(_, count)| count.is_none()) && self.other.is_empty() {
            return Ok(None);
        }
        let mut counts = TokenCounts::new();
        for (kind, count) in named {
            counts.set(kind, count.unwrap_or(0));
        }
        for (name, count) in &self.other {
            if super::usage::PROVIDER_FIELDS.contains(&name.as_str()) {
                return Err(EntryError(super::usage::provider_field_in_tokens(name)));
            }
            let kind = tokencontroller_core::TokenKind::new(name)
                .map_err(|error| EntryError(format!("tokens: {error}")))?;
            let added = counts
                .get(&kind)
                .checked_add(*count)
                .ok_or_else(|| EntryError("the tokens are too many to add up".to_owned()))?;
            counts.set(kind, added);
        }
        Ok(Some(counts))
    }

    /// Counts as the token entry schema writes them.
    #[must_use]
    pub fn of(counts: &TokenCounts) -> Self {
        let common = |kind: tokencontroller_core::TokenKind| Some(counts.get(&kind));
        Self {
            input: common(tokencontroller_core::TokenKind::INPUT),
            output: common(tokencontroller_core::TokenKind::OUTPUT),
            cache_read: common(tokencontroller_core::TokenKind::CACHE_READ),
            cache_write: common(tokencontroller_core::TokenKind::CACHE_WRITE),
            other: counts
                .iter()
                .filter(|(kind, _)| !tokencontroller_core::TokenKind::COMMON.contains(kind))
                .map(|(kind, count)| (kind.to_string(), count))
                .collect(),
        }
    }
}

/// Facts about the session. All optional. A fact with no field of its own
/// is kept as a signal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Facts {
    #[serde(default)]
    pub turns: Option<u64>,
    #[serde(default)]
    pub tool_calls: Option<u64>,
    #[serde(default)]
    pub retries: Option<u64>,
    #[serde(default)]
    pub duration_seconds: Option<u64>,
    #[serde(default)]
    pub subagents: Option<u64>,
    #[serde(default)]
    pub files_touched: Option<u64>,
    /// Where the result is, such as the pull request's URL.
    #[serde(default)]
    pub result: Option<String>,
    /// Any other fact, by name, kept as a signal.
    #[serde(flatten)]
    #[schema(value_type = Object)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// Names and values that came with the session and help to assign it
/// (ADR 0028). The named ones have their own fields; any other signal is
/// sent by its name, such as `organization.id`, and kept as it came. A
/// signal named like a tag, such as `project`, is the sender's own
/// assignment. Content text (prompts, responses, tool output, file
/// contents) is removed on arrival.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Signals {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub working_directory: Option<String>,
    /// Such as `github.com/kestrel/storefront`.
    #[serde(default)]
    pub repository: Option<String>,
    /// The pull request number.
    #[serde(default)]
    pub pull_request: Option<u64>,
    #[serde(default)]
    pub pull_request_title: Option<String>,
    #[serde(default)]
    pub subagent_type: Option<String>,
    /// Keys found in prompts, the session title and the pull request
    /// title, such as `KD-214`. Only the keys, never the text.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Values from the repository's `.tokencontroller.toml`, by name.
    #[serde(default)]
    pub config: BTreeMap<String, String>,
    /// Any other signal, by name, such as `organization.id`.
    #[serde(flatten)]
    #[schema(value_type = Object)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Signals {
    /// The signals as the core carries them, with the session facts that
    /// have no field of their own.
    #[must_use]
    pub fn core(&self, facts: &Facts) -> tokencontroller_core::Signals {
        let mut other = facts.other.clone();
        other.extend(self.other.clone());
        tokencontroller_core::Signals {
            branch: self.branch.clone(),
            working_directory: self.working_directory.clone(),
            // One spelling on every route, so one rule matches them all.
            repository: self.repository.as_deref().map(|raw| {
                tokencontroller_core::repository::name(raw).unwrap_or_else(|| raw.to_owned())
            }),
            pull_request: self.pull_request,
            pull_request_title: self.pull_request_title.clone(),
            subagent_type: self.subagent_type.clone(),
            prompt_keys: self.keys.clone(),
            config: self.config.clone(),
            resource: BTreeMap::new(),
            other,
        }
    }

    /// Removes every signal whose name holds content text, and answers
    /// how many were removed.
    pub fn remove_content_text(&mut self) -> usize {
        let before = self.other.len();
        self.other
            .retain(|name, _| !super::otlp::is_content_text_name(name));
        before.saturating_sub(self.other.len())
    }
}

fn check_signals(signals: &Signals, facts: &Facts) -> Result<(), EntryError> {
    let count = signals.other.len().saturating_add(facts.other.len());
    if count > MAX_SIGNALS {
        return Err(EntryError(format!(
            "a token entry carries at most {MAX_SIGNALS} signals beyond the named ones"
        )));
    }
    for (name, value) in signals.other.iter().chain(&facts.other) {
        label("signal name", name)?;
        if value.to_string().chars().count() > MAX_SIGNAL_LEN {
            return Err(EntryError(format!(
                "signal {name} is longer than {MAX_SIGNAL_LEN} characters: send a value, not a transcript"
            )));
        }
    }
    Ok(())
}

/// A provider as bills spell it: small letters, digits and `_`, such as
/// `anthropic` or `aws_bedrock`.
#[must_use]
pub fn is_provider(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// One token entry as it arrives: one message, or one session with its
/// messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTokenEntry {
    /// The product the agent ran on, such as `claude-code` or `support-desk`.
    pub agent_harness: String,
    /// A label for the agent, such as "review bot".
    #[serde(default)]
    pub agent_name: Option<String>,
    /// Who charges for the model calls, spelled as bills spell it, such as
    /// `anthropic`, `aws_bedrock` or `openai`, when the sender knows it.
    /// It is never guessed from the model's name: without it, the message's
    /// contract names its provider (ADR 0028).
    #[serde(default)]
    pub provider: Option<String>,
    /// The model that did the work.
    pub model: String,
    /// When the session started.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    /// When the session ended.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub ended_at: OffsetDateTime,
    /// Counts by kind. A kind left out has no tokens; no kind at all is a
    /// count error. Send `tokens`, or the provider's `usage` object.
    #[serde(default)]
    pub tokens: Option<TokensInput>,
    /// Instead of `tokens`: the `usage` object of one provider API response,
    /// pasted as it came, read on the server with `usage_format`.
    #[serde(default)]
    #[schema(value_type = Option<super::usage::ProviderUsageSchema>)]
    pub usage: Option<serde_json::Value>,
    /// Whose usage object `usage` is: `anthropic` (Messages API, also
    /// through `OpenRouter`), `openai` (Responses or Chat Completions API,
    /// also through `OpenRouter`) or `litellm`. An `OpenRouter` run's
    /// `deferred_tools_details` counts the whole run in every shape.
    /// Required with `usage`.
    #[serde(default)]
    #[schema(value_type = Option<super::usage::UsageFormat>)]
    pub usage_format: Option<String>,
    /// The provider's id for the API response, such as Anthropic's
    /// `msg_…` or `OpenAI`'s `resp_…` or `chatcmpl-…`. It is the message id
    /// of the call, so sending the same response again counts it once, with
    /// or without a `session_id`.
    #[serde(default)]
    pub response_id: Option<String>,
    /// The agent's own cost figure in US dollars, a fact about the message.
    /// The cost shown is counts × the price table.
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "0.031")]
    pub reported_cost: Option<Amount>,
    /// What the session did, from one line to a short report.
    #[serde(default)]
    pub summary: Option<String>,
    /// Session facts.
    #[serde(default)]
    pub facts: Facts,
    /// A feature key, such as `KD-214`. Wins over every rule.
    #[serde(default)]
    pub feature: Option<String>,
    /// A project, by key.
    #[serde(default)]
    pub project: Option<String>,
    /// Any other tags, one value per tag name. They win over rules.
    #[serde(default)]
    #[schema(value_type = TagsSchema)]
    pub tags: BTreeMap<String, String>,
    /// Facts about the session that rules read.
    #[serde(default)]
    pub signals: Signals,
    /// The agent harness's id for the session. Required for a session
    /// record.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The session's model calls. With them, a session that telemetry also
    /// reported is counted exactly once, call by call.
    #[serde(default)]
    pub messages: Vec<NewMessage>,
    /// How the session is split. Without it the session is one split, or
    /// rules split it.
    #[serde(default)]
    pub splits: Vec<NewSplit>,
    /// The sender's own id for the entry, such as `claude-code:<session
    /// id>`. Sending it again adds nothing.
    #[serde(default)]
    pub local_id: Option<String>,
}

/// One part of a split: a fraction, or exactly these messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = EntrySplit)]
pub struct NewSplit {
    /// The part's fraction, as a number or a decimal string such as `"0.6"`.
    /// The fractions add up to 1.
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "0.6")]
    pub fraction: Option<Amount>,
    /// Instead of a fraction: the messages this part covers, exactly.
    #[serde(default)]
    pub message_ids: Vec<String>,
    #[serde(default)]
    #[schema(value_type = TagsSchema)]
    pub tags: BTreeMap<String, String>,
}

/// One model call of a session record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewMessage {
    /// The agent harness's id for this call, unique within the session.
    pub message_id: String,
    /// When the call was made.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub at: OffsetDateTime,
    /// Counts by kind.
    pub tokens: TokensInput,
    /// The model of this call, when it differs from the session's.
    #[serde(default)]
    pub model: Option<String>,
    /// The agent's own cost figure for this call, in US dollars.
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "0.0042")]
    pub reported_cost: Option<Amount>,
}

/// A token entry that passed every check, read into what the store needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTokenEntry {
    pub entry: NewTokenEntry,
    /// The provider the sender named, if any.
    pub provider: Option<String>,
    /// The tags the entry names: `feature`, `project` and `tags` together.
    pub tags: BTreeMap<String, String>,
    pub reported_cost: Option<Money>,
    /// The messages: the entry's own, or the one message a record without
    /// messages stands for.
    pub messages: Vec<CheckedMessage>,
    /// The splits, read: by fraction as weights at [`FRACTION_SCALE`], or
    /// by message ids.
    pub splits: Vec<CheckedSplit>,
    /// Whether splits by fraction split each of the entry's messages
    /// rather than its whole session, as for a CSV row of one message's
    /// parts. The token entries endpoint splits the session.
    pub fractions_per_message: bool,
}

impl CheckedTokenEntry {
    /// The token kinds the entry's messages count that are not among
    /// [`TokenKind::KNOWN`](tokencontroller_core::TokenKind::KNOWN).
    #[must_use]
    pub fn other_kinds(&self) -> BTreeSet<tokencontroller_core::TokenKind> {
        self.messages
            .iter()
            .filter_map(|message| message.tokens.as_ref())
            .flat_map(TokenCounts::iter)
            .map(|(kind, _)| kind)
            .filter(|kind| !tokencontroller_core::TokenKind::KNOWN.contains(kind))
            .cloned()
            .collect()
    }
}

/// One model call that passed the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedMessage {
    pub message_id: String,
    pub model: String,
    pub at: OffsetDateTime,
    /// `None` when no kind was sent: a count error.
    pub tokens: Option<TokenCounts>,
    pub reported_cost: Option<Money>,
}

/// One part of a split, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSplit {
    pub weight: u64,
    pub message_ids: Vec<String>,
    pub tags: BTreeMap<String, String>,
}

/// Why a token entry is refused, in words for the person who sent it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct EntryError(pub String);

fn label(field: &str, value: &str) -> Result<(), EntryError> {
    if value.trim().is_empty() {
        return Err(EntryError(format!("{field} must not be empty")));
    }
    if value.trim() != value {
        return Err(EntryError(format!(
            "{field} must not start or end with a space"
        )));
    }
    if value.chars().count() > MAX_LABEL_LEN {
        return Err(EntryError(format!(
            "{field} is longer than {MAX_LABEL_LEN} characters"
        )));
    }
    Ok(())
}

fn optional_label(field: &str, value: Option<&String>) -> Result<(), EntryError> {
    value.map_or(Ok(()), |value| label(field, value))
}

fn cost(field: &str, value: Option<&Amount>) -> Result<Option<Money>, EntryError> {
    let Some(amount) = value else {
        return Ok(None);
    };
    let money = match amount {
        Amount::Number(number) => money_from_json_number(number, Currency::USD),
        Amount::Text(text) => money_from_decimal(text, Currency::USD),
    }
    .map_err(|error| EntryError(format!("{field}: {error}")))?;
    if money.nanos().is_negative() {
        return Err(EntryError(format!("{field} must not be negative")));
    }
    Ok(Some(money))
}

/// A tag name: lowercase letters, digits, `_` and `-`, starting with a
/// letter.
#[must_use]
pub fn is_tag_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name.len() <= 40
}

/// The id of the one message a session record without messages stands
/// for.
pub const WHOLE_SESSION_MESSAGE: &str = "session";

impl NewTokenEntry {
    /// Checks the token entry against the schema's rules and reads its
    /// amounts.
    ///
    /// # Errors
    ///
    /// An [`EntryError`] naming the first field that is wrong.
    pub fn check(mut self) -> Result<CheckedTokenEntry, EntryError> {
        label("agent_harness", &self.agent_harness)?;
        optional_label("response_id", self.response_id.as_ref())?;
        let read = self.read_tokens()?;
        self.tokens = Some(read.tokens);
        if self.reported_cost.is_none() {
            self.reported_cost = read.reported_cost.map(Amount::Number);
        }
        for (name, value) in read.signals {
            self.signals
                .other
                .entry(name)
                .or_insert(serde_json::Value::String(value));
        }
        optional_label("agent_name", self.agent_name.as_ref())?;
        label("model", &self.model)?;
        optional_label("feature", self.feature.as_ref())?;
        optional_label("project", self.project.as_ref())?;
        optional_label("session_id", self.session_id.as_ref())?;
        optional_label("local_id", self.local_id.as_ref())?;
        if self.ended_at < self.started_at {
            return Err(EntryError("ended_at is before started_at".to_owned()));
        }
        if let Some(summary) = &self.summary
            && summary.chars().count() > MAX_SUMMARY_LEN
        {
            return Err(EntryError(format!(
                "summary is longer than {MAX_SUMMARY_LEN} characters: send what the session did, not its transcript"
            )));
        }
        check_tags(&self.tags)?;
        let mut tags = self.tags.clone();
        for (field, value) in [("feature", &self.feature), ("project", &self.project)] {
            if let Some(value) = value {
                if let Some(tag_value) = self.tags.get(field)
                    && tag_value != value
                {
                    return Err(EntryError(format!(
                        "{field} is {value:?} but tags.{field} is {tag_value:?}: send one"
                    )));
                }
                tags.insert(field.to_owned(), value.clone());
            }
        }
        for key in &self.signals.keys {
            label("signals.keys", key)?;
        }
        if let Some(provider) = &self.provider
            && !is_provider(provider)
        {
            return Err(EntryError(format!(
                "provider {provider:?} is not a provider: use small letters, digits and _, such as anthropic"
            )));
        }
        check_signals(&self.signals, &self.facts)?;
        let provider = self.provider.clone();
        let reported_cost = cost("reported_cost", self.reported_cost.as_ref())?;
        let mut messages = self.check_messages(reported_cost)?;
        self.add_other_model_calls(&mut messages, read.other_model_calls)?;
        let splits = self.check_splits(&messages)?;
        Ok(CheckedTokenEntry {
            provider,
            tags,
            reported_cost,
            messages,
            splits,
            fractions_per_message: false,
            entry: self,
        })
    }

    /// The entry's counts: `tokens` as sent, or the provider's `usage`
    /// object read into token kinds.
    fn read_tokens(&self) -> Result<super::usage::UsageRead, EntryError> {
        match (&self.tokens, &self.usage, &self.usage_format) {
            (Some(_), Some(_), _) => Err(EntryError(
                "send either tokens or usage, not both".to_owned(),
            )),
            (Some(tokens), None, None) => Ok(super::usage::UsageRead {
                tokens: tokens.clone(),
                ..super::usage::UsageRead::default()
            }),
            (Some(_) | None, None, Some(_)) => Err(EntryError(
                "usage_format goes with usage: send the provider's usage object as usage".to_owned(),
            )),
            (None, Some(usage), Some(format)) => {
                if !self.messages.is_empty() {
                    return Err(EntryError(
                        "usage is one API response: send each response as its own token entry with its response_id, or send messages with tokens".to_owned(),
                    ));
                }
                super::usage::read(super::usage::UsageFormat::parse(format)?, usage)
            }
            (None, Some(_), None) => Err(EntryError(
                "usage_format is missing: say whose usage object usage is, \"anthropic\", \"openai\" or \"litellm\"".to_owned(),
            )),
            (None, None, None) => Err(EntryError(
                "tokens is missing: send the counts by kind as tokens, or the provider's usage object as usage with usage_format".to_owned(),
            )),
        }
    }

    /// Adds a message for each call of another model inside the one API
    /// response, such as an Anthropic advisor, so it is priced at its own
    /// model's rates. Its id is the response's message id with the step's
    /// kind and number, the same each time the response is sent.
    fn add_other_model_calls(
        &self,
        messages: &mut Vec<CheckedMessage>,
        calls: Vec<super::usage::OtherModelCall>,
    ) -> Result<(), EntryError> {
        let Some(base) = messages.first().map(|message| message.message_id.clone()) else {
            return Ok(());
        };
        for (number, call) in (1_u32..).zip(calls) {
            let plain = !call.kind.is_empty()
                && call.kind.len() <= 40
                && call
                    .kind
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let kind = if plain { call.kind } else { "call".to_owned() };
            let model = call.model.unwrap_or_else(|| self.model.clone());
            label("usage.iterations model", &model)?;
            messages.push(CheckedMessage {
                message_id: format!("{base}:{kind}:{number}"),
                model,
                at: self.ended_at,
                tokens: call.tokens.counts()?,
                reported_cost: None,
            });
        }
        Ok(())
    }

    /// The counts as read by [`NewTokenEntry::check`].
    fn counts(&self) -> Result<Option<TokenCounts>, EntryError> {
        self.tokens.as_ref().map_or(Ok(None), TokensInput::counts)
    }

    fn check_messages(
        &self,
        reported_cost: Option<Money>,
    ) -> Result<Vec<CheckedMessage>, EntryError> {
        if self.messages.is_empty() {
            return Ok(vec![CheckedMessage {
                message_id: self
                    .response_id
                    .clone()
                    .unwrap_or_else(|| WHOLE_SESSION_MESSAGE.to_owned()),
                model: self.model.clone(),
                at: self.ended_at,
                tokens: self.counts()?,
                reported_cost,
            }]);
        }
        if self.response_id.is_some() {
            return Err(EntryError(
                "response_id names one API response: give each of the messages its own message_id instead".to_owned(),
            ));
        }
        if self.messages.len() > MAX_MESSAGES {
            return Err(EntryError(format!(
                "a token entry carries at most {MAX_MESSAGES} messages"
            )));
        }
        if self.session_id.is_none() {
            return Err(EntryError(
                "messages need the session_id they belong to".to_owned(),
            ));
        }
        let mut seen = BTreeSet::new();
        let mut sum = Some(TokenCounts::default());
        let mut checked = Vec::new();
        for message in &self.messages {
            label("message_id", &message.message_id)?;
            optional_label("message model", message.model.as_ref())?;
            if !seen.insert(message.message_id.as_str()) {
                return Err(EntryError(format!(
                    "message {:?} appears twice",
                    message.message_id
                )));
            }
            let tokens = message.tokens.counts()?;
            sum = match (sum, tokens.clone()) {
                (Some(sum), Some(tokens)) => Some(sum.checked_add(&tokens).ok_or_else(|| {
                    EntryError("the messages' tokens are too many to add up".to_owned())
                })?),
                _ => None,
            };
            checked.push(CheckedMessage {
                message_id: message.message_id.clone(),
                model: message.model.clone().unwrap_or_else(|| self.model.clone()),
                at: message.at,
                tokens,
                reported_cost: cost("message reported_cost", message.reported_cost.as_ref())?,
            });
        }
        if let (Some(sum), Some(tokens)) = (sum, self.counts()?)
            && sum != tokens
        {
            return Err(EntryError(
                "tokens must equal the sum of the messages' tokens".to_owned(),
            ));
        }
        Ok(checked)
    }

    fn check_splits(&self, messages: &[CheckedMessage]) -> Result<Vec<CheckedSplit>, EntryError> {
        if self.splits.is_empty() {
            return Ok(Vec::new());
        }
        for split in &self.splits {
            check_tags(&split.tags)?;
        }
        let by_message = self
            .splits
            .iter()
            .all(|split| !split.message_ids.is_empty() && split.fraction.is_none());
        let by_fraction = self
            .splits
            .iter()
            .all(|split| split.message_ids.is_empty() && split.fraction.is_some());
        if by_message {
            if self.messages.is_empty() {
                return Err(EntryError(
                    "splits by message_ids need the entry's messages".to_owned(),
                ));
            }
            let mut covered = BTreeSet::new();
            for id in self.splits.iter().flat_map(|split| &split.message_ids) {
                if !covered.insert(id.as_str()) {
                    return Err(EntryError(format!("message {id:?} is in two splits")));
                }
            }
            let known: BTreeSet<&str> = messages
                .iter()
                .map(|message| message.message_id.as_str())
                .collect();
            if covered != known {
                return Err(EntryError(
                    "splits by message_ids must hold every message of the entry exactly once"
                        .to_owned(),
                ));
            }
            return Ok(self
                .splits
                .iter()
                .map(|split| CheckedSplit {
                    weight: 1,
                    message_ids: split.message_ids.clone(),
                    tags: split.tags.clone(),
                })
                .collect());
        }
        if by_fraction {
            let mut weights = Vec::new();
            let mut total = Decimal::ZERO;
            for split in &self.splits {
                let fraction = fraction(split.fraction.as_ref())?;
                total = total
                    .checked_add(fraction)
                    .ok_or_else(|| EntryError("the fractions do not add up".to_owned()))?;
                weights.push(weight(fraction)?);
            }
            if total != Decimal::ONE {
                return Err(EntryError(format!(
                    "the fractions add up to {total}, not 1"
                )));
            }
            return Ok(self
                .splits
                .iter()
                .zip(weights)
                .map(|(split, weight)| CheckedSplit {
                    weight,
                    message_ids: Vec::new(),
                    tags: split.tags.clone(),
                })
                .collect());
        }
        Err(EntryError(
            "splits are either all by fraction or all by message_ids".to_owned(),
        ))
    }
}

fn fraction(amount: Option<&Amount>) -> Result<Decimal, EntryError> {
    let amount = amount.ok_or_else(|| EntryError("a split needs a fraction".to_owned()))?;
    let fraction = amount
        .decimal()
        .map_err(|error| EntryError(format!("fraction: {error}")))?;
    if fraction <= Decimal::ZERO || fraction > Decimal::ONE {
        return Err(EntryError(format!(
            "a fraction is above 0 and at most 1, not {fraction}"
        )));
    }
    if fraction.scale() > FRACTION_SCALE && fraction.normalize().scale() > FRACTION_SCALE {
        return Err(EntryError(format!(
            "a fraction has at most {FRACTION_SCALE} decimals, not {fraction}"
        )));
    }
    Ok(fraction)
}

fn weight(fraction: Decimal) -> Result<u64, EntryError> {
    let scaled = fraction
        .checked_mul(Decimal::from(10_u64.pow(FRACTION_SCALE)))
        .ok_or_else(|| EntryError("the fraction does not fit".to_owned()))?
        .normalize();
    u64::try_from(scaled).map_err(|_| EntryError(format!("{fraction} is not a fraction")))
}

/// Checks tags named by hand or sent: names on the wire's rules, never
/// `person`, values not empty and not too long.
///
/// # Errors
///
/// [`EntryError`] for the first tag that breaks a rule.
pub fn check_tags(tags: &BTreeMap<String, String>) -> Result<(), EntryError> {
    for (name, value) in tags {
        if !is_tag_name(name) {
            return Err(EntryError(format!(
                "tag name {name:?} must be lowercase letters, digits, _ or -, starting with a letter"
            )));
        }
        if name == PERSON_TAG {
            return Err(EntryError(
                "tag \"person\" is set from the token that sends the token entry".to_owned(),
            ));
        }
        label(&format!("tag {name}"), value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs_example() -> serde_json::Value {
        // The call on the docs page Collect > Token entries endpoint.
        serde_json::json!({
            "agent_harness": "support-desk",
            "agent_name": "email answers",
            "model": "claude-sonnet-5",
            "started_at": "2026-09-18T09:12:00Z",
            "ended_at": "2026-09-18T09:14:10Z",
            "tokens": { "input": 4120, "output": 610, "cache_read": 18200, "cache_write": 0 },
            "reported_cost": 0.031,
            "summary": "Answered refund question for order 1182",
            "project": "support",
            "tags": { "client": "acme" },
            "facts": { "turns": 3, "result": "https://example.com/pr/1" }
        })
    }

    fn checked(value: serde_json::Value) -> Result<CheckedTokenEntry, EntryError> {
        serde_json::from_value::<NewTokenEntry>(value)
            .map_err(|error| EntryError(error.to_string()))?
            .check()
    }

    #[test]
    fn the_docs_example_is_accepted() {
        let entry = checked(docs_example()).unwrap();
        assert_eq!(entry.reported_cost.unwrap().nanos(), 31_000_000);
        // Nothing is guessed from the model's name.
        assert_eq!(entry.provider, None);
        assert_eq!(entry.tags["client"], "acme");
        assert_eq!(entry.tags["project"], "support");
        assert_eq!(entry.messages.len(), 1);
        assert_eq!(entry.messages[0].message_id, WHOLE_SESSION_MESSAGE);
        assert_eq!(
            entry.messages[0]
                .tokens
                .as_ref()
                .unwrap()
                .get(&tokencontroller_core::TokenKind::CACHE_READ),
            18_200
        );
        assert_eq!(entry.entry.facts.turns, Some(3));
    }

    #[test]
    fn token_kinds_are_open_and_a_kind_left_out_has_none() {
        let mut value = docs_example();
        value["tokens"] = serde_json::json!({"input": 1, "output": 2, "cache_read": 3});
        let entry = checked(value).unwrap();
        let tokens = entry.messages[0].tokens.as_ref().unwrap();
        assert_eq!(tokens.get(&tokencontroller_core::TokenKind::INPUT), 1);
        assert_eq!(tokens.get(&tokencontroller_core::TokenKind::CACHE_WRITE), 0);

        let mut finer = docs_example();
        finer["tokens"] = serde_json::json!({
            "input": 1, "cache_write_5m": 2, "cache_write_1h": 3, "reasoning": 4
        });
        let entry = checked(finer).unwrap();
        let tokens = entry.messages[0].tokens.as_ref().unwrap();
        assert_eq!(
            tokens.get(&tokencontroller_core::TokenKind::CACHE_WRITE_1H),
            3
        );
        assert_eq!(
            tokens.get(&tokencontroller_core::TokenKind::new("reasoning").unwrap()),
            4
        );
        assert_eq!(TokensInput::of(tokens).other.get("reasoning"), Some(&4));
        assert_eq!(TokensInput::of(tokens).input, Some(1));

        // No kind at all is a count error, never zero.
        let mut none = docs_example();
        none["tokens"] = serde_json::json!({});
        assert!(checked(none).unwrap().messages[0].tokens.is_none());

        let mut bad = docs_example();
        bad["tokens"] = serde_json::json!({"Thinking": 4});
        assert!(checked(bad).unwrap_err().0.contains("token kind"));
    }

    #[test]
    fn signals_and_facts_are_open() {
        let mut value = docs_example();
        value["signals"] = serde_json::json!({
            "branch": "KD-1-fix",
            "organization.id": "6f1e2a3b-0000",
            "seats": 3
        });
        value["facts"] = serde_json::json!({"turns": 2, "pauses": 4});
        let entry = checked(value).unwrap();
        let core = entry.entry.signals.core(&entry.entry.facts);
        assert_eq!(core.branch.as_deref(), Some("KD-1-fix"));
        assert_eq!(
            core.other.get("organization.id"),
            Some(&serde_json::json!("6f1e2a3b-0000"))
        );
        assert_eq!(core.other.get("seats"), Some(&serde_json::json!(3)));
        assert_eq!(core.other.get("pauses"), Some(&serde_json::json!(4)));
        assert_eq!(entry.entry.facts.turns, Some(2));

        let mut signals = entry.entry.signals;
        signals
            .other
            .insert("prompt".to_owned(), serde_json::json!("Fix the build"));
        assert_eq!(signals.remove_content_text(), 1);
        assert!(!signals.other.contains_key("prompt"));
        assert!(signals.other.contains_key("organization.id"));

        let mut many = docs_example();
        let lots: serde_json::Map<String, serde_json::Value> = (0..=MAX_SIGNALS)
            .map(|index| (format!("s{index}"), serde_json::json!(1)))
            .collect();
        many["signals"] = serde_json::Value::Object(lots);
        assert!(checked(many).unwrap_err().0.contains("at most"));

        let mut long = docs_example();
        long["signals"] = serde_json::json!({"note": "x".repeat(MAX_SIGNAL_LEN)});
        assert!(checked(long).unwrap_err().0.contains("not a transcript"));
    }

    #[test]
    fn a_provider_is_any_name_spelled_as_bills_spell_it() {
        assert!(is_provider("anthropic"));
        assert!(is_provider("acme_cloud2"));
        assert!(!is_provider(""));
        assert!(!is_provider("Acme"));
        assert!(!is_provider(&"a".repeat(41)));
        assert!(is_provider(&"a".repeat(40)));
        let mut value = docs_example();
        value["provider"] = serde_json::json!("acme_cloud");
        assert_eq!(
            checked(value).unwrap().provider.as_deref(),
            Some("acme_cloud")
        );
    }

    #[test]
    fn unknown_fields_and_missing_required_fields_are_refused() {
        for removed in ["placed_by", "request_id", "ticket", "share_percent"] {
            let mut value = docs_example();
            value[removed] = serde_json::json!("x");
            assert!(checked(value).is_err(), "{removed}");
        }
        let mut value = docs_example();
        value.as_object_mut().unwrap().remove("model");
        assert!(checked(value).is_err());
    }

    #[test]
    fn a_providers_usage_object_takes_the_place_of_tokens() {
        let mut value = docs_example();
        value.as_object_mut().unwrap().remove("tokens");
        value["usage_format"] = serde_json::json!("openai");
        value["usage"] = serde_json::json!({
            "input_tokens": 1840,
            "input_tokens_details": {"cached_tokens": 1536},
            "output_tokens": 420,
            "output_tokens_details": {"reasoning_tokens": 256}
        });
        value["response_id"] = serde_json::json!("resp_0a1b2c");
        let entry = checked(value.clone()).unwrap();
        assert_eq!(entry.messages.len(), 1);
        // The provider's response id is the message id, so a retry is the
        // same message.
        assert_eq!(entry.messages[0].message_id, "resp_0a1b2c");
        let tokens = entry.messages[0].tokens.as_ref().unwrap();
        assert_eq!(tokens.get(&tokencontroller_core::TokenKind::INPUT), 304);
        assert_eq!(
            tokens.get(&tokencontroller_core::TokenKind::CACHE_READ),
            1536
        );
        assert_eq!(tokens.get(&tokencontroller_core::TokenKind::OUTPUT), 420);
        assert_eq!(tokens.iter().filter(|(_, count)| *count > 0).count(), 3);

        let refused = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut broken = value.clone();
            change(&mut broken);
            checked(broken).unwrap_err().0
        };
        assert_eq!(
            refused(&|body| body["tokens"] = serde_json::json!({"input": 1})),
            "send either tokens or usage, not both"
        );
        assert!(
            refused(&|body| {
                body.as_object_mut().unwrap().remove("usage_format");
            })
            .starts_with("usage_format is missing")
        );
        assert!(
            refused(&|body| {
                body.as_object_mut().unwrap().remove("usage");
            })
            .starts_with("usage_format goes with usage")
        );
        assert!(
            refused(&|body| {
                body.as_object_mut().unwrap().remove("usage");
                body.as_object_mut().unwrap().remove("usage_format");
            })
            .starts_with("tokens is missing")
        );
        assert!(
            refused(&|body| body["usage_format"] = serde_json::json!("azure"))
                .contains("must be \"anthropic\", \"openai\" or \"litellm\"")
        );
        assert!(
            refused(&|body| {
                body["session_id"] = serde_json::json!("s1");
                body["messages"] = serde_json::json!([{
                    "message_id": "m1", "at": "2026-09-18T09:13:00Z", "tokens": {"input": 1}
                }]);
            })
            .starts_with("usage is one API response")
        );
    }

    #[test]
    fn a_providers_field_name_is_no_token_kind() {
        let mut value = docs_example();
        value["tokens"] = serde_json::json!({"input_tokens": 2048, "output_tokens": 503});
        let message = checked(value).unwrap_err().0;
        assert!(
            message.contains("is a field of a provider's usage object"),
            "{message}"
        );
    }

    #[test]
    fn each_rule_names_its_field() {
        let cases = [
            (
                "agent_harness",
                serde_json::json!(" "),
                "agent_harness must not be empty",
            ),
            (
                "ended_at",
                serde_json::json!("2026-09-18T09:00:00Z"),
                "ended_at is before started_at",
            ),
            (
                "reported_cost",
                serde_json::json!(-0.5),
                "reported_cost must not be negative",
            ),
            (
                "tags",
                serde_json::json!({"Team": "web"}),
                "tag name \"Team\"",
            ),
            (
                "tags",
                serde_json::json!({"person": "ana"}),
                "set from the token",
            ),
            ("tags", serde_json::json!({"project": "web"}), "send one"),
            (
                "tags",
                serde_json::json!({"team": ""}),
                "tag team must not be empty",
            ),
            (
                "summary",
                serde_json::json!("x".repeat(10_001)),
                "not its transcript",
            ),
            (
                "model",
                serde_json::json!("m".repeat(201)),
                "longer than 200",
            ),
            (
                "provider",
                serde_json::json!("acme-cloud"),
                "provider \"acme-cloud\" is not a provider",
            ),
        ];
        for (field, value, expected) in cases {
            let mut body = docs_example();
            body[field] = value;
            let error = checked(body).unwrap_err().0;
            assert!(error.contains(expected), "{field}: {error}");
        }
    }

    #[test]
    fn messages_must_add_up_to_the_entry() {
        let mut body = docs_example();
        body["session_id"] = serde_json::json!("s-1");
        body["tokens"] =
            serde_json::json!({"input": 10, "output": 5, "cache_read": 0, "cache_write": 0});
        body["messages"] = serde_json::json!([
            {"message_id": "m1", "at": "2026-09-18T09:12:30Z", "tokens": {"input": 4, "output": 2, "cache_read": 0, "cache_write": 0}, "reported_cost": 0.01},
            {"message_id": "m2", "model": "claude-haiku-5", "at": "2026-09-18T09:13:30Z", "tokens": {"input": 6, "output": 3, "cache_read": 0, "cache_write": 0}}
        ]);
        let entry = checked(body.clone()).unwrap();
        assert_eq!(entry.messages.len(), 2);
        assert_eq!(entry.messages[0].model, "claude-sonnet-5");
        assert_eq!(entry.messages[1].model, "claude-haiku-5");
        assert_eq!(entry.messages[0].reported_cost.unwrap().nanos(), 10_000_000);

        let mut wrong_sum = body.clone();
        wrong_sum["tokens"]["input"] = serde_json::json!(11);
        assert!(
            checked(wrong_sum)
                .unwrap_err()
                .0
                .contains("sum of the messages")
        );

        let mut twice = body.clone();
        twice["messages"][1]["message_id"] = serde_json::json!("m1");
        assert!(checked(twice).unwrap_err().0.contains("appears twice"));

        let mut no_session = body;
        no_session.as_object_mut().unwrap().remove("session_id");
        assert!(checked(no_session).unwrap_err().0.contains("session_id"));
    }

    #[test]
    fn costs_may_be_numbers_or_decimal_strings() {
        let mut body = docs_example();
        body["reported_cost"] = serde_json::json!("0.031");
        assert_eq!(
            checked(body).unwrap().reported_cost.unwrap().nanos(),
            31_000_000
        );
        let mut body = docs_example();
        body["reported_cost"] = serde_json::json!("lots");
        assert!(checked(body).unwrap_err().0.contains("reported_cost"));
    }

    fn with_two_messages() -> serde_json::Value {
        let mut body = docs_example();
        body["session_id"] = serde_json::json!("s-1");
        body["tokens"] =
            serde_json::json!({"input": 3, "output": 0, "cache_read": 0, "cache_write": 0});
        body["messages"] = serde_json::json!([
            {"message_id": "m1", "at": "2026-09-18T09:12:30Z", "tokens": {"input": 1, "output": 0, "cache_read": 0, "cache_write": 0}},
            {"message_id": "m2", "at": "2026-09-18T09:13:30Z", "tokens": {"input": 2, "output": 0, "cache_read": 0, "cache_write": 0}}
        ]);
        body
    }

    #[test]
    fn splits_by_message_hold_every_message_once() {
        let mut body = with_two_messages();
        body["splits"] = serde_json::json!([
            {"message_ids": ["m1"], "tags": {"feature": "KD-1"}},
            {"message_ids": ["m2"], "tags": {"feature": "KD-2"}}
        ]);
        let entry = checked(body.clone()).unwrap();
        assert_eq!(entry.splits.len(), 2);
        assert_eq!(entry.splits[1].message_ids, vec!["m2"]);

        let mut missing = body.clone();
        missing["splits"][1]["message_ids"] = serde_json::json!(["m1"]);
        assert!(checked(missing).unwrap_err().0.contains("in two splits"));

        let mut partial = body;
        partial["splits"] = serde_json::json!([{"message_ids": ["m1"]}]);
        assert!(checked(partial).unwrap_err().0.contains("exactly once"));
    }

    #[test]
    fn fractions_add_up_to_one() {
        let mut body = docs_example();
        body["splits"] = serde_json::json!([
            {"fraction": 0.6, "tags": {"feature": "KD-1"}},
            {"fraction": "0.4", "tags": {"feature": "KD-2"}}
        ]);
        let entry = checked(body.clone()).unwrap();
        assert_eq!(entry.splits[0].weight, 600_000);
        assert_eq!(entry.splits[1].weight, 400_000);

        let mut short = body.clone();
        short["splits"][1]["fraction"] = serde_json::json!("0.39");
        assert!(checked(short).unwrap_err().0.contains("not 1"));

        let mut zero = body.clone();
        zero["splits"] = serde_json::json!([{"fraction": 1}, {"fraction": 0}]);
        assert!(checked(zero).unwrap_err().0.contains("above 0"));

        let mut fine = body;
        fine["splits"] = serde_json::json!([{"fraction": "0.3333333"}, {"fraction": "0.6666667"}]);
        assert!(checked(fine).unwrap_err().0.contains("decimals"));

        let mut mixed = with_two_messages();
        mixed["splits"] = serde_json::json!([{"fraction": 0.5}, {"message_ids": ["m1", "m2"]}]);
        assert!(checked(mixed).unwrap_err().0.contains("either all"));
    }

    #[test]
    fn signals_become_the_cores_signals() {
        let signals: Signals = serde_json::from_value(serde_json::json!({
            "branch": "feature/KD-1",
            "repository": "github.com/kestrel/shop",
            "pull_request": 12,
            "pull_request_title": "KD-1 refund flow",
            "subagent_type": "review",
            "keys": ["KD-1"],
            "config": {"project": "shop"}
        }))
        .unwrap();
        let core = signals.core(&Facts::default());
        assert_eq!(core.prompt_keys, vec!["KD-1"]);
        assert_eq!(core.pull_request, Some(12));
        assert_eq!(core.config.get("project").map(String::as_str), Some("shop"));
        assert!(core.resource.is_empty());
    }

    #[test]
    fn tag_names_follow_one_pattern() {
        assert!(is_tag_name("team"));
        assert!(is_tag_name("cost-center_2"));
        assert!(!is_tag_name(""));
        assert!(!is_tag_name("2team"));
        assert!(!is_tag_name("Team"));
        assert!(!is_tag_name("team name"));
    }
}
