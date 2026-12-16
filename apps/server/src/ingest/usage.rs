//! A provider's own usage object, as its API returns it, read into token
//! kinds on the server (docs: Collect > Token entries endpoint, "Usage
//! objects"). A sender pastes `usage` from an Anthropic Messages response or
//! an `OpenAI` Responses or Chat Completions response and names its shape in
//! `usage_format`; nobody has to know how each provider counts.
//!
//! The two shapes count differently, and the reading below follows each
//! provider's own documentation:
//!
//! - Anthropic: `input_tokens` holds only the tokens that were neither read
//!   from nor written to the cache. Cache reads and writes come apart, and
//!   `cache_creation` tells the 5-minute writes from the 1-hour ones.
//! - `OpenAI`: `input_tokens` (Chat: `prompt_tokens`) holds every input
//!   token, the cached ones (`cached_tokens`) and the cache writes
//!   (`cache_write_tokens`) included, so both are taken out of input.
//!   `output_tokens` (Chat: `completion_tokens`) holds the reasoning tokens,
//!   which are never counted a second time.

use serde::Serialize;
use serde_json::Value;
use tokencontroller_core::TokenKind;
use utoipa::ToSchema;

use super::entry::{EntryError, TokensInput};

/// Whose usage object `usage` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageFormat {
    /// The `usage` of an Anthropic Messages response.
    Anthropic,
    /// The `usage` of an `OpenAI` Responses or Chat Completions response.
    Openai,
}

impl UsageFormat {
    /// Reads the format's name.
    ///
    /// # Errors
    ///
    /// An [`EntryError`] for any other name.
    pub fn parse(name: &str) -> Result<Self, EntryError> {
        match name {
            "anthropic" => Ok(Self::Anthropic),
            "openai" => Ok(Self::Openai),
            other => Err(EntryError(format!(
                "usage_format must be \"anthropic\" or \"openai\", not {other:?}"
            ))),
        }
    }
}

/// Names that only a provider's usage object has. Sent as token kinds in
/// `tokens`, they would be counted under a kind no price row has.
pub const PROVIDER_FIELDS: [&str; 10] = [
    "input_tokens",
    "output_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
    "cache_creation",
    "server_tool_use",
    "prompt_tokens",
    "completion_tokens",
    "total_tokens",
    "input_tokens_details",
];

/// What to tell a sender who put a provider's field into `tokens`.
#[must_use]
pub fn provider_field_in_tokens(name: &str) -> String {
    format!(
        "tokens.{name} is a field of a provider's usage object, not a token kind: send the object as it came as \"usage\" with \"usage_format\": \"anthropic\" or \"openai\" instead of \"tokens\", or name the kinds input, output, cache_read and cache_write"
    )
}

/// Reads a provider's usage object into token kinds.
///
/// # Errors
///
/// An [`EntryError`] naming the field that is missing, is not a count, or
/// belongs to the other provider's shape.
pub fn read(format: UsageFormat, usage: &Value) -> Result<TokensInput, EntryError> {
    if !usage.is_object() {
        return Err(EntryError(
            "usage must be the provider's usage object, such as {\"input_tokens\": 1840, \"output_tokens\": 420}".to_owned(),
        ));
    }
    match format {
        UsageFormat::Anthropic => anthropic(usage),
        UsageFormat::Openai => openai(usage),
    }
}

/// The value at `path`, or `None` when it is left out or `null`.
fn at<'a>(usage: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut value = usage;
    for name in path {
        value = value.get(name)?;
    }
    (!value.is_null()).then_some(value)
}

/// The count at `path`: `None` when left out or `null`.
fn count(usage: &Value, path: &[&str]) -> Result<Option<u64>, EntryError> {
    at(usage, path)
        .map(|value| {
            value.as_u64().ok_or_else(|| {
                EntryError(format!(
                    "usage.{} must be a whole number of 0 or more, not {value}",
                    path.join(".")
                ))
            })
        })
        .transpose()
}

/// The count at `path`, which the provider always sends.
fn required(usage: &Value, path: &[&str]) -> Result<u64, EntryError> {
    count(usage, path)?.ok_or_else(|| {
        EntryError(format!(
            "usage.{} is missing: send the usage object as the provider returned it",
            path.join(".")
        ))
    })
}

/// Refuses a field that only the other provider's shape has, naming the
/// format that fits.
fn refuse_other_shape(usage: &Value, fields: &[&str], fits: &str) -> Result<(), EntryError> {
    match fields.iter().find(|name| at(usage, &[name]).is_some()) {
        Some(name) => Err(EntryError(format!(
            "usage.{name} belongs to the {fits} usage object: set usage_format to \"{fits}\""
        ))),
        None => Ok(()),
    }
}

fn anthropic(usage: &Value) -> Result<TokensInput, EntryError> {
    refuse_other_shape(
        usage,
        &[
            "prompt_tokens",
            "completion_tokens",
            "input_tokens_details",
            "output_tokens_details",
        ],
        "openai",
    )?;
    let mut tokens = TokensInput {
        input: Some(required(usage, &["input_tokens"])?),
        output: Some(required(usage, &["output_tokens"])?),
        cache_read: count(usage, &["cache_read_input_tokens"])?,
        ..TokensInput::default()
    };
    let written = count(usage, &["cache_creation_input_tokens"])?;
    if at(usage, &["cache_creation"]).is_some() {
        let five = count(usage, &["cache_creation", "ephemeral_5m_input_tokens"])?.unwrap_or(0);
        let hour = count(usage, &["cache_creation", "ephemeral_1h_input_tokens"])?.unwrap_or(0);
        let sum = five
            .checked_add(hour)
            .ok_or_else(|| EntryError("usage.cache_creation is too large to add up".to_owned()))?;
        if let Some(written) = written
            && written != sum
        {
            return Err(EntryError(format!(
                "usage.cache_creation_input_tokens is {written} but usage.cache_creation adds up to {sum}; Anthropic sends them equal"
            )));
        }
        tokens
            .other
            .insert(TokenKind::CACHE_WRITE_5M.to_string(), five);
        tokens
            .other
            .insert(TokenKind::CACHE_WRITE_1H.to_string(), hour);
    } else {
        tokens.cache_write = written;
    }
    // A web search is charged apart from the tokens. Web fetches cost
    // nothing beyond the tokens they bring in, so they are left out.
    if let Some(searches) = count(usage, &["server_tool_use", "web_search_requests"])? {
        tokens
            .other
            .insert(TokenKind::WEB_SEARCH.to_string(), searches);
    }
    Ok(tokens)
}

/// The input tokens left once the cached and cache-written ones are taken
/// out, as `OpenAI` counts them inside input.
fn uncached(input: u64, input_field: &str, part: u64, part_field: &str) -> Result<u64, EntryError> {
    input.checked_sub(part).ok_or_else(|| {
        EntryError(format!(
            "usage.{part_field} ({part}) is more than usage.{input_field} ({input}); OpenAI counts cached tokens inside {input_field}"
        ))
    })
}

fn openai(usage: &Value) -> Result<TokensInput, EntryError> {
    refuse_other_shape(
        usage,
        &[
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "cache_creation",
            "server_tool_use",
        ],
        "anthropic",
    )?;
    let chat =
        at(usage, &["prompt_tokens"]).is_some() || at(usage, &["completion_tokens"]).is_some();
    let responses =
        at(usage, &["input_tokens"]).is_some() || at(usage, &["output_tokens"]).is_some();
    let (input_field, output_field, details) = match (chat, responses) {
        (true, true) => {
            return Err(EntryError(
                "usage has both prompt_tokens (Chat Completions) and input_tokens (Responses): send one response's usage".to_owned(),
            ));
        }
        (true, false) => (
            "prompt_tokens",
            "completion_tokens",
            "prompt_tokens_details",
        ),
        _ => ("input_tokens", "output_tokens", "input_tokens_details"),
    };
    let input = required(usage, &[input_field])?;
    let output = required(usage, &[output_field])?;
    let cached = count(usage, &[details, "cached_tokens"])?.unwrap_or(0);
    let written = count(usage, &[details, "cache_write_tokens"])?.unwrap_or(0);
    let cached_field = format!("{details}.cached_tokens");
    let after_reads = uncached(input, input_field, cached, &cached_field)?;
    let written_field = format!("{details}.cache_write_tokens");
    let fresh = uncached(after_reads, input_field, written, &written_field)?;
    let mut tokens = TokensInput {
        input: Some(fresh),
        // Reasoning tokens are inside the output tokens: never a kind of
        // their own here, or they would count twice.
        output: Some(output),
        cache_read: Some(cached),
        ..TokensInput::default()
    };
    if written > 0 {
        let by_length = [details, "cache_write_tokens_details"];
        if at(usage, &by_length).is_some() {
            let half_hour = count(
                usage,
                &[details, "cache_write_tokens_details", "ttl_30m_tokens"],
            )?
            .unwrap_or(0);
            let half_day = count(
                usage,
                &[details, "cache_write_tokens_details", "ttl_12h_tokens"],
            )?
            .unwrap_or(0);
            if half_hour.checked_add(half_day) != Some(written) {
                return Err(EntryError(format!(
                    "usage.{details}.cache_write_tokens is {written} but usage.{details}.cache_write_tokens_details adds up to something else; OpenAI sends them equal"
                )));
            }
            tokens.other.insert("cache_write_30m".to_owned(), half_hour);
            tokens.other.insert("cache_write_12h".to_owned(), half_day);
        } else {
            tokens.cache_write = Some(written);
        }
    }
    Ok(tokens)
}

/// The usage object as the OpenAPI document shows it: the fields of the
/// three shapes the endpoint reads. Any other field is left as it came and
/// does not count.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
#[schema(as = ProviderUsage)]
pub struct ProviderUsageSchema {
    /// Anthropic: input tokens that were neither read from nor written to
    /// the cache. `OpenAI` Responses: every input token, cached ones
    /// included.
    pub input_tokens: Option<u64>,
    /// Anthropic and `OpenAI` Responses: output tokens, reasoning included.
    pub output_tokens: Option<u64>,
    /// Anthropic: tokens written to the cache.
    pub cache_creation_input_tokens: Option<u64>,
    /// Anthropic: tokens read from the cache.
    pub cache_read_input_tokens: Option<u64>,
    /// Anthropic: the cache writes by how long they are kept.
    pub cache_creation: Option<AnthropicCacheCreation>,
    /// Anthropic: server tools the call ran.
    pub server_tool_use: Option<AnthropicServerToolUse>,
    /// `OpenAI` Responses: what the input tokens hold.
    pub input_tokens_details: Option<OpenaiInputDetails>,
    /// `OpenAI` Responses: what the output tokens hold.
    pub output_tokens_details: Option<OpenaiOutputDetails>,
    /// `OpenAI` Chat Completions: every input token, cached ones included.
    pub prompt_tokens: Option<u64>,
    /// `OpenAI` Chat Completions: output tokens, reasoning included.
    pub completion_tokens: Option<u64>,
    /// `OpenAI` Chat Completions: what the prompt tokens hold.
    pub prompt_tokens_details: Option<OpenaiInputDetails>,
    /// `OpenAI` Chat Completions: what the completion tokens hold.
    pub completion_tokens_details: Option<OpenaiOutputDetails>,
    /// `OpenAI`: the sum of the others. Not read.
    pub total_tokens: Option<u64>,
}

/// Anthropic's `usage.cache_creation`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct AnthropicCacheCreation {
    /// Counted as `cache_write_5m`.
    pub ephemeral_5m_input_tokens: Option<u64>,
    /// Counted as `cache_write_1h`.
    pub ephemeral_1h_input_tokens: Option<u64>,
}

/// Anthropic's `usage.server_tool_use`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct AnthropicServerToolUse {
    /// Counted as `web_search`, one per search.
    pub web_search_requests: Option<u64>,
    /// Not counted: a web fetch costs only the tokens it brings in.
    pub web_fetch_requests: Option<u64>,
}

/// `OpenAI`'s `input_tokens_details` or `prompt_tokens_details`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct OpenaiInputDetails {
    /// Read from the cache: counted as `cache_read` and taken out of input.
    pub cached_tokens: Option<u64>,
    /// Written to the cache: counted as a cache write and taken out of
    /// input.
    pub cache_write_tokens: Option<u64>,
    /// The cache writes by how long they are kept: `ttl_30m_tokens` as
    /// `cache_write_30m`, `ttl_12h_tokens` as `cache_write_12h`.
    pub cache_write_tokens_details: Option<OpenaiCacheWriteDetails>,
}

/// `OpenAI`'s `cache_write_tokens_details`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct OpenaiCacheWriteDetails {
    pub ttl_30m_tokens: Option<u64>,
    pub ttl_12h_tokens: Option<u64>,
}

/// `OpenAI`'s `output_tokens_details` or `completion_tokens_details`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct OpenaiOutputDetails {
    /// Already inside the output tokens; not counted again.
    pub reasoning_tokens: Option<u64>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn kind(tokens: &TokensInput, name: &str) -> Option<u64> {
        tokens.other.get(name).copied()
    }

    #[test]
    fn an_anthropic_usage_object_is_read_as_it_came() {
        let tokens = read(
            UsageFormat::Anthropic,
            &json!({
                "input_tokens": 2048,
                "cache_creation_input_tokens": 248,
                "cache_read_input_tokens": 18200,
                "cache_creation": {"ephemeral_5m_input_tokens": 148, "ephemeral_1h_input_tokens": 100},
                "output_tokens": 503,
                "server_tool_use": {"web_search_requests": 2, "web_fetch_requests": 1},
                "service_tier": "standard"
            }),
        )
        .unwrap();
        assert_eq!(tokens.input, Some(2048));
        assert_eq!(tokens.output, Some(503));
        assert_eq!(tokens.cache_read, Some(18200));
        assert_eq!(tokens.cache_write, None);
        assert_eq!(kind(&tokens, "cache_write_5m"), Some(148));
        assert_eq!(kind(&tokens, "cache_write_1h"), Some(100));
        assert_eq!(kind(&tokens, "web_search"), Some(2));
        assert_eq!(kind(&tokens, "web_fetch"), None);

        // Without the breakdown, the writes are of unknown length.
        let plain = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 10, "output_tokens": 5, "cache_creation_input_tokens": 7}),
        )
        .unwrap();
        assert_eq!(plain.cache_write, Some(7));
        assert!(plain.other.is_empty());

        let uneven = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 1, "output_tokens": 1, "cache_creation_input_tokens": 9,
                    "cache_creation": {"ephemeral_5m_input_tokens": 4}}),
        )
        .unwrap_err();
        assert!(
            uneven.0.contains("cache_creation_input_tokens is 9"),
            "{uneven}"
        );
    }

    #[test]
    fn openai_cached_tokens_come_out_of_input_and_reasoning_stays_in_output() {
        let responses = read(
            UsageFormat::Openai,
            &json!({
                "input_tokens": 1840,
                "input_tokens_details": {"cached_tokens": 1536},
                "output_tokens": 420,
                "output_tokens_details": {"reasoning_tokens": 256},
                "total_tokens": 2260
            }),
        )
        .unwrap();
        assert_eq!(responses.input, Some(304));
        assert_eq!(responses.cache_read, Some(1536));
        assert_eq!(responses.output, Some(420));
        assert!(responses.other.is_empty(), "{:?}", responses.other);

        let chat = read(
            UsageFormat::Openai,
            &json!({
                "prompt_tokens": 1840,
                "prompt_tokens_details": {"cached_tokens": 1536, "audio_tokens": 0},
                "completion_tokens": 420,
                "completion_tokens_details": {"reasoning_tokens": 256},
                "total_tokens": 2260
            }),
        )
        .unwrap();
        assert_eq!(chat, responses);

        // Null details, as some servers send, read as none.
        let bare = read(
            UsageFormat::Openai,
            &json!({"prompt_tokens": 10, "completion_tokens": 2, "prompt_tokens_details": null}),
        )
        .unwrap();
        assert_eq!((bare.input, bare.cache_read), (Some(10), Some(0)));
    }

    #[test]
    fn openai_cache_writes_come_out_of_input_by_how_long_they_are_kept() {
        let tokens = read(
            UsageFormat::Openai,
            &json!({
                "input_tokens": 12000,
                "input_tokens_details": {
                    "cached_tokens": 4000,
                    "cache_write_tokens": 7000,
                    "cache_write_tokens_details": {"ttl_30m_tokens": 3000, "ttl_12h_tokens": 4000}
                },
                "output_tokens": 10
            }),
        )
        .unwrap();
        assert_eq!(tokens.input, Some(1000));
        assert_eq!(tokens.cache_read, Some(4000));
        assert_eq!(kind(&tokens, "cache_write_30m"), Some(3000));
        assert_eq!(kind(&tokens, "cache_write_12h"), Some(4000));
        assert_eq!(tokens.cache_write, None);

        let plain = read(
            UsageFormat::Openai,
            &json!({"input_tokens": 100, "output_tokens": 1,
                    "input_tokens_details": {"cache_write_tokens": 40}}),
        )
        .unwrap();
        assert_eq!((plain.input, plain.cache_write), (Some(60), Some(40)));

        let uneven = read(
            UsageFormat::Openai,
            &json!({"input_tokens": 100, "output_tokens": 1,
                    "input_tokens_details": {"cache_write_tokens": 40,
                        "cache_write_tokens_details": {"ttl_30m_tokens": 1, "ttl_12h_tokens": 1}}}),
        )
        .unwrap_err();
        assert!(uneven.0.contains("cache_write_tokens is 40"), "{uneven}");
    }

    #[test]
    fn a_usage_object_that_does_not_fit_names_its_field() {
        let wrong = |format, usage: Value| read(format, &usage).unwrap_err().0;
        assert!(
            wrong(
                UsageFormat::Anthropic,
                json!({"prompt_tokens": 1, "completion_tokens": 1})
            )
            .contains("usage.prompt_tokens belongs to the openai usage object")
        );
        assert!(
            wrong(
                UsageFormat::Openai,
                json!({"input_tokens": 1, "output_tokens": 1, "cache_read_input_tokens": 5})
            )
            .contains("set usage_format to \"anthropic\"")
        );
        assert!(
            wrong(UsageFormat::Anthropic, json!({"output_tokens": 1}))
                .contains("usage.input_tokens is missing")
        );
        assert!(
            wrong(
                UsageFormat::Openai,
                json!({"input_tokens": "12", "output_tokens": 1})
            )
            .contains("usage.input_tokens must be a whole number")
        );
        assert!(
            wrong(
                UsageFormat::Openai,
                json!({"input_tokens": 10, "output_tokens": 1,
                "input_tokens_details": {"cached_tokens": 11}})
            )
            .contains("is more than usage.input_tokens")
        );
        assert!(
            wrong(
                UsageFormat::Openai,
                json!({"input_tokens": 1, "prompt_tokens": 1})
            )
            .contains("both prompt_tokens")
        );
        assert!(wrong(UsageFormat::Openai, json!([1, 2])).contains("usage must be"));
        assert!(
            UsageFormat::parse("anthropic-messages")
                .unwrap_err()
                .0
                .contains("must be \"anthropic\" or \"openai\"")
        );
        assert_eq!(UsageFormat::parse("openai").unwrap(), UsageFormat::Openai);
    }
}
