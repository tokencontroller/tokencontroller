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

use std::collections::BTreeMap;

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
    /// The `usage` of an `OpenAI` Responses or Chat Completions response,
    /// and of the APIs that copy its shape, such as `OpenRouter`.
    Openai,
    /// The `usage` of a `LiteLLM` response: `OpenAI`'s Chat Completions
    /// shape with Anthropic's cache fields added.
    Litellm,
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
            "litellm" => Ok(Self::Litellm),
            other => Err(EntryError(format!(
                "usage_format must be \"anthropic\", \"openai\" or \"litellm\", not {other:?}"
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

/// What one usage object holds: the counts of the call itself, and the
/// calls inside it that another model made and that are billed at that
/// model's prices, such as Anthropic's advisor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageRead {
    /// The call's counts, by kind.
    pub tokens: TokensInput,
    /// The calls of another model, in the order the response lists them.
    pub other_model_calls: Vec<OtherModelCall>,
    /// What the object says about how the call is priced, as signals:
    /// `service_tier` (such as `batch` or `fast`) and `cloud.region` (such
    /// as `us`). A signal the sender set wins.
    pub signals: BTreeMap<String, String>,
    /// The cost the provider or router reported in the object, such as
    /// `OpenRouter`'s `cost`: a fact about the message, never its figure.
    pub reported_cost: Option<serde_json::Number>,
}

/// A call inside one API response that another model made, such as an
/// Anthropic `advisor_message` iteration. It becomes a message of its own,
/// so it is priced at its model's rates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherModelCall {
    /// What the response calls it, such as `advisor_message`.
    pub kind: String,
    /// The model the response names; `None` when it names none.
    pub model: Option<String>,
    pub tokens: TokensInput,
}

/// Reads a provider's usage object into token kinds.
///
/// A field the reading below does not know is left as it came: it stays
/// in the received record and does not count. Providers add fields often,
/// and a call that happened must never be refused for one.
///
/// # Errors
///
/// An [`EntryError`] naming the field that is missing or is not a count,
/// or, when the object has the other provider's shape, the format that
/// fits.
pub fn read(format: UsageFormat, usage: &Value) -> Result<UsageRead, EntryError> {
    if !usage.is_object() {
        return Err(EntryError(
            "usage must be the provider's usage object, such as {\"input_tokens\": 1840, \"output_tokens\": 420}".to_owned(),
        ));
    }
    match format {
        UsageFormat::Anthropic => anthropic(usage),
        UsageFormat::Openai if is_litellm(usage) => litellm(usage),
        UsageFormat::Openai => Ok(UsageRead {
            tokens: openai(usage)?,
            reported_cost: reported_cost(usage),
            ..UsageRead::default()
        }),
        UsageFormat::Litellm => litellm(usage),
    }
}

/// Whether an object sent as `OpenAI`'s is `LiteLLM`'s: the Chat
/// Completions shape with Anthropic's cache fields, which `OpenAI` itself
/// never sends.
fn is_litellm(usage: &Value) -> bool {
    at(usage, &["prompt_tokens"]).is_some()
        && ["cache_creation_input_tokens", "cache_read_input_tokens"]
            .iter()
            .any(|name| at(usage, &[name]).is_some())
}

/// `OpenRouter`'s `cost`, when it is a number of 0 or more.
fn reported_cost(usage: &Value) -> Option<serde_json::Number> {
    at(usage, &["cost"])
        .and_then(Value::as_number)
        .filter(|number| number.as_f64().is_some_and(|cost| cost >= 0.0))
        .cloned()
}

/// The value at `path`, or `None` when it is left out or `null`.
fn at<'a>(usage: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut value = usage;
    for name in path {
        value = value.get(name)?;
    }
    (!value.is_null()).then_some(value)
}

/// The count at `path` below `object`, which the sender sees as `name`
/// (`usage`, or `usage.iterations[1]`): `None` when left out or `null`.
fn count_in(object: &Value, name: &str, path: &[&str]) -> Result<Option<u64>, EntryError> {
    at(object, path)
        .map(|value| {
            value.as_u64().ok_or_else(|| {
                EntryError(format!(
                    "{name}.{} must be a whole number of 0 or more, not {value}",
                    path.join(".")
                ))
            })
        })
        .transpose()
}

/// The count at `path`: `None` when left out or `null`.
fn count(usage: &Value, path: &[&str]) -> Result<Option<u64>, EntryError> {
    count_in(usage, "usage", path)
}

/// The count at `path` below `object`, which the provider always sends.
fn required_in(object: &Value, name: &str, path: &[&str]) -> Result<u64, EntryError> {
    count_in(object, name, path)?.ok_or_else(|| {
        EntryError(format!(
            "{name}.{} is missing: send the usage object as the provider returned it",
            path.join(".")
        ))
    })
}

/// The count at `path`, which the provider always sends.
fn required(usage: &Value, path: &[&str]) -> Result<u64, EntryError> {
    required_in(usage, "usage", path)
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

/// Adds `more` to `tokens`, kind by kind.
fn add(tokens: &mut TokensInput, more: &TokensInput) -> Result<(), EntryError> {
    let too_many = || EntryError("usage holds too many tokens to add up".to_owned());
    let sum = |one: Option<u64>, two: Option<u64>| match (one, two) {
        (None, None) => Ok(None),
        (one, two) => one
            .unwrap_or(0)
            .checked_add(two.unwrap_or(0))
            .map(Some)
            .ok_or_else(too_many),
    };
    tokens.input = sum(tokens.input, more.input)?;
    tokens.output = sum(tokens.output, more.output)?;
    tokens.cache_read = sum(tokens.cache_read, more.cache_read)?;
    tokens.cache_write = sum(tokens.cache_write, more.cache_write)?;
    for (kind, count) in &more.other {
        let entry = tokens.other.entry(kind.clone()).or_insert(0);
        *entry = entry.checked_add(*count).ok_or_else(too_many)?;
    }
    Ok(())
}

/// `OpenRouter`'s totals of a multi-turn run, `(prompt, completion)`, from
/// `deferred_tools_details`, which uses `prompt_tokens` and
/// `completion_tokens` in every API's shape. `None` when the object has
/// none.
fn run_totals(usage: &Value) -> Result<Option<(u64, u64)>, EntryError> {
    const RUN: &str = "deferred_tools_details";
    if at(usage, &[RUN]).is_none() {
        return Ok(None);
    }
    let either = |names: [&str; 2]| -> Result<u64, EntryError> {
        let [own, other] = names;
        match count(usage, &[RUN, own])? {
            Some(found) => Ok(found),
            None => count(usage, &[RUN, other])?.ok_or_else(|| {
                EntryError(format!(
                    "usage.{RUN}.{own} is missing: send the usage object as OpenRouter returned it"
                ))
            }),
        }
    };
    let prompt = either(["prompt_tokens", "input_tokens"])?;
    let completion = either(["completion_tokens", "output_tokens"])?;
    Ok(Some((prompt, completion)))
}

/// The counts of an Anthropic-shaped object from an `OpenRouter` run: the
/// native fields hold the last turn, `deferred_tools_details` the whole
/// run's prompt and completion. The last turn keeps its cache counts; the
/// prompt tokens of the turns before it count as input, and the output is
/// the run's.
fn anthropic_run(usage: &Value, mut last: TokensInput) -> Result<TokensInput, EntryError> {
    let Some((prompt, completion)) = run_totals(usage)? else {
        return Ok(last);
    };
    let too_many = || EntryError("usage holds too many tokens to add up".to_owned());
    let last_prompt = [last.input, last.cache_read, last.cache_write]
        .into_iter()
        .flatten()
        .chain(
            last.other
                .iter()
                .filter(|(kind, _)| kind.starts_with("cache_write"))
                .map(|(_, count)| *count),
        )
        .try_fold(0_u64, u64::checked_add)
        .ok_or_else(too_many)?;
    let earlier = prompt.checked_sub(last_prompt).ok_or_else(|| {
        EntryError(format!(
            "usage.deferred_tools_details.prompt_tokens ({prompt}) is less than the last turn's input, cache reads and cache writes ({last_prompt}); OpenRouter counts the whole run there"
        ))
    })?;
    last.input = Some(
        last.input
            .unwrap_or(0)
            .checked_add(earlier)
            .ok_or_else(too_many)?,
    );
    last.output = Some(completion);
    Ok(last)
}

fn anthropic(usage: &Value) -> Result<UsageRead, EntryError> {
    // Fields of OpenAI's shape that change what input_tokens means: with
    // them, the object is OpenAI's and would be counted wrong here. Any
    // other field is left as it came: Anthropic's object grows
    // (output_tokens_details, inference_geo, service_tier, speed,
    // iterations) and a field it adds must never turn a real call away.
    refuse_other_shape(usage, &["prompt_tokens", "completion_tokens"], "openai")?;
    let openai_input_details = ["cached_tokens", "cache_write_tokens"]
        .iter()
        .any(|name| at(usage, &["input_tokens_details", name]).is_some());
    if openai_input_details {
        return Err(EntryError(
            "usage.input_tokens_details belongs to the openai usage object: set usage_format to \"openai\"".to_owned(),
        ));
    }
    let mut read = UsageRead {
        tokens: anthropic_run(usage, anthropic_counts(usage, "usage")?)?,
        signals: anthropic_signals(usage),
        reported_cost: reported_cost(usage),
        ..UsageRead::default()
    };
    // The top-level counts cover the iterations of type "message" only.
    // Every other iteration, such as a compaction, is billed on top: by
    // the same model when it names none, else by the model it names, such
    // as an advisor.
    let Some(iterations) = at(usage, &["iterations"]) else {
        return Ok(read);
    };
    let iterations = iterations.as_array().ok_or_else(|| {
        EntryError("usage.iterations must be a list, as Anthropic sends it".to_owned())
    })?;
    for (index, iteration) in iterations.iter().enumerate() {
        let name = format!("usage.iterations[{index}]");
        let kind = iteration
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "message" {
            continue;
        }
        let tokens = anthropic_counts(iteration, &name)?;
        match iteration.get("model").and_then(Value::as_str) {
            Some(model) => read.other_model_calls.push(OtherModelCall {
                kind: kind.to_owned(),
                model: Some(model.to_owned()),
                tokens,
            }),
            None => add(&mut read.tokens, &tokens)?,
        }
    }
    Ok(read)
}

/// `LiteLLM`'s usage object: `prompt_tokens` holds every input token, the
/// cache reads (`cached_tokens`, also `cache_read_input_tokens`) and the
/// cache writes (`cache_creation_input_tokens`) included, so both are taken
/// out of input. For an Anthropic model it also copies `server_tool_use`,
/// `service_tier`, `inference_geo`, `speed` and `iterations`; its counts
/// already hold every step but an advisor's.
fn litellm(usage: &Value) -> Result<UsageRead, EntryError> {
    let input = required(usage, &["prompt_tokens"])?;
    let output = required(usage, &["completion_tokens"])?;
    let cached = match count(usage, &["prompt_tokens_details", "cached_tokens"])? {
        Some(cached) => cached,
        None => count(usage, &["cache_read_input_tokens"])?.unwrap_or(0),
    };
    let written = match count(usage, &["cache_creation_input_tokens"])? {
        Some(written) => written,
        None => count(usage, &["prompt_tokens_details", "cache_creation_tokens"])?.unwrap_or(0),
    };
    let after_reads = uncached(
        input,
        "prompt_tokens",
        cached,
        "prompt_tokens_details.cached_tokens",
    )?;
    let fresh = uncached(
        after_reads,
        "prompt_tokens",
        written,
        "cache_creation_input_tokens",
    )?;
    let mut tokens = TokensInput {
        input: Some(fresh),
        output: Some(output),
        cache_read: Some(cached),
        ..TokensInput::default()
    };
    let by_length = ["prompt_tokens_details", "cache_creation_token_details"];
    if written > 0 && at(usage, &by_length).is_some() {
        let lengths = [
            (
                "ephemeral_5m_input_tokens",
                TokenKind::CACHE_WRITE_5M.to_string(),
            ),
            ("ephemeral_30m_input_tokens", "cache_write_30m".to_owned()),
            (
                "ephemeral_1h_input_tokens",
                TokenKind::CACHE_WRITE_1H.to_string(),
            ),
            ("ephemeral_12h_input_tokens", "cache_write_12h".to_owned()),
        ];
        let mut sum = 0_u64;
        for (field, kind) in lengths {
            if let Some(tokens_of) = count(
                usage,
                &[
                    "prompt_tokens_details",
                    "cache_creation_token_details",
                    field,
                ],
            )? {
                sum = sum.checked_add(tokens_of).ok_or_else(|| {
                    EntryError("usage.prompt_tokens_details.cache_creation_token_details is too large to add up".to_owned())
                })?;
                tokens.other.insert(kind, tokens_of);
            }
        }
        if sum != written {
            return Err(EntryError(format!(
                "usage.cache_creation_input_tokens is {written} but usage.prompt_tokens_details.cache_creation_token_details adds up to {sum}; LiteLLM sends them equal"
            )));
        }
    } else if written > 0 {
        tokens.cache_write = Some(written);
    }
    if let Some(searches) = count(usage, &["server_tool_use", "web_search_requests"])? {
        tokens
            .other
            .insert(TokenKind::WEB_SEARCH.to_string(), searches);
    }
    let mut other_model_calls = Vec::new();
    if let Some(iterations) = at(usage, &["iterations"]).and_then(Value::as_array) {
        for (index, iteration) in iterations.iter().enumerate() {
            let Some(model) = iteration.get("model").and_then(Value::as_str) else {
                continue;
            };
            let kind = iteration
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            other_model_calls.push(OtherModelCall {
                kind: kind.to_owned(),
                model: Some(model.to_owned()),
                tokens: anthropic_counts(iteration, &format!("usage.iterations[{index}]"))?,
            });
        }
    }
    Ok(UsageRead {
        tokens,
        other_model_calls,
        signals: anthropic_signals(usage),
        reported_cost: reported_cost(usage),
    })
}

/// How Anthropic says the call is priced: fast mode (`speed: "fast"`) and
/// the Batch API (`service_tier: "batch"`) as the signal `service_tier`,
/// US-only inference (`inference_geo: "us"`) as `cloud.region`. Standard
/// and Priority Tier calls are billed at the standard prices, and global
/// inference is the default, so they set nothing.
fn anthropic_signals(usage: &Value) -> BTreeMap<String, String> {
    let text = |name: &str| {
        at(usage, &[name])
            .and_then(Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
    };
    let mut signals = BTreeMap::new();
    let tier = match (text("speed").as_deref(), text("service_tier")) {
        (Some("fast"), _) => Some("fast".to_owned()),
        (_, Some(tier))
            if tier != "priority" && tokencontroller_core::tier_name(Some(&tier)).is_some() =>
        {
            Some(tier)
        }
        _ => None,
    };
    if let Some(tier) = tier {
        signals.insert(tokencontroller_core::SERVICE_TIER_SIGNAL.to_owned(), tier);
    }
    if let Some(geo) = text("inference_geo").filter(|geo| geo != "global") {
        signals.insert(tokencontroller_core::REGION_SIGNAL.to_owned(), geo);
    }
    signals
}

/// The counts of one Anthropic usage object or one of its iterations,
/// which the sender sees as `name`.
fn anthropic_counts(usage: &Value, name: &str) -> Result<TokensInput, EntryError> {
    let mut tokens = TokensInput {
        input: Some(required_in(usage, name, &["input_tokens"])?),
        // Thinking tokens (output_tokens_details.thinking_tokens) are
        // inside the output tokens: never counted a second time.
        output: Some(required_in(usage, name, &["output_tokens"])?),
        cache_read: count_in(usage, name, &["cache_read_input_tokens"])?,
        ..TokensInput::default()
    };
    let written = count_in(usage, name, &["cache_creation_input_tokens"])?;
    if at(usage, &["cache_creation"]).is_some() {
        let five = count_in(
            usage,
            name,
            &["cache_creation", "ephemeral_5m_input_tokens"],
        )?
        .unwrap_or(0);
        let hour = count_in(
            usage,
            name,
            &["cache_creation", "ephemeral_1h_input_tokens"],
        )?
        .unwrap_or(0);
        let sum = five
            .checked_add(hour)
            .ok_or_else(|| EntryError(format!("{name}.cache_creation is too large to add up")))?;
        if let Some(written) = written
            && written != sum
        {
            return Err(EntryError(format!(
                "{name}.cache_creation_input_tokens is {written} but {name}.cache_creation adds up to {sum}; Anthropic sends them equal"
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
    if let Some(searches) = count_in(usage, name, &["server_tool_use", "web_search_requests"])? {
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
    // OpenRouter's multi-turn runs count the last turn in the native
    // fields and the whole run in deferred_tools_details: the whole run is
    // what was billed. The last turn's cache counts stay as they are; the
    // other turns' prompts count as input, as nothing tells their cache
    // reads apart.
    let (input, output) = match run_totals(usage)? {
        Some(run) => run,
        None => (
            required(usage, &[input_field])?,
            required(usage, &[output_field])?,
        ),
    };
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
    /// Anthropic and `OpenAI` Responses: what the output tokens hold.
    pub output_tokens_details: Option<OpenaiOutputDetails>,
    /// Anthropic: the sampling steps of the call. The top-level counts
    /// hold the steps of type `message`; every other step is counted on
    /// top, as a message of its own when it names another model.
    pub iterations: Option<Vec<AnthropicIteration>>,
    /// Anthropic: where the call ran, such as `global` or `us`. Anything
    /// but `global` becomes the signal `cloud.region`, so `us` is priced
    /// at the US-only prices.
    pub inference_geo: Option<String>,
    /// Anthropic: the service tier, such as `standard` or `batch`. `batch`
    /// becomes the signal `service_tier`, priced at the Batch API prices.
    pub service_tier: Option<String>,
    /// Anthropic: `standard` or `fast`. `fast` becomes the signal
    /// `service_tier: fast`, priced at the fast mode prices.
    pub speed: Option<String>,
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

/// `output_tokens_details` (Anthropic and `OpenAI`) or
/// `completion_tokens_details` (`OpenAI`).
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct OpenaiOutputDetails {
    /// `OpenAI`: already inside the output tokens; not counted again.
    pub reasoning_tokens: Option<u64>,
    /// Anthropic: already inside the output tokens; not counted again.
    pub thinking_tokens: Option<u64>,
}

/// One entry of Anthropic's `usage.iterations`.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToSchema)]
pub struct AnthropicIteration {
    /// `message` (inside the top-level counts), `compaction`,
    /// `advisor_message` or another step.
    #[schema(rename = "type")]
    pub kind: Option<String>,
    /// The model of an advisor step.
    pub model: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tokens_read(format: UsageFormat, usage: &Value) -> Result<TokensInput, EntryError> {
        read(format, usage).map(|read| read.tokens)
    }

    fn kind(tokens: &TokensInput, name: &str) -> Option<u64> {
        tokens.other.get(name).copied()
    }

    #[test]
    fn an_anthropic_usage_object_is_read_as_it_came() {
        let tokens = tokens_read(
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
        let plain = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 10, "output_tokens": 5, "cache_creation_input_tokens": 7}),
        )
        .unwrap();
        assert_eq!(plain.cache_write, Some(7));
        assert!(plain.other.is_empty());

        let uneven = tokens_read(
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
        let responses = tokens_read(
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

        let chat = tokens_read(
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
        let bare = tokens_read(
            UsageFormat::Openai,
            &json!({"prompt_tokens": 10, "completion_tokens": 2, "prompt_tokens_details": null}),
        )
        .unwrap();
        assert_eq!((bare.input, bare.cache_read), (Some(10), Some(0)));
    }

    #[test]
    fn openai_cache_writes_come_out_of_input_by_how_long_they_are_kept() {
        let tokens = tokens_read(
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

        let plain = tokens_read(
            UsageFormat::Openai,
            &json!({"input_tokens": 100, "output_tokens": 1,
                    "input_tokens_details": {"cache_write_tokens": 40}}),
        )
        .unwrap();
        assert_eq!((plain.input, plain.cache_write), (Some(60), Some(40)));

        let uneven = tokens_read(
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
        let wrong = |format, usage: Value| tokens_read(format, &usage).unwrap_err().0;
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
            wrong(
                UsageFormat::Anthropic,
                json!({"input_tokens": 10, "output_tokens": 1,
                       "input_tokens_details": {"cached_tokens": 8}})
            )
            .contains("usage.input_tokens_details belongs to the openai usage object")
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
                .contains("must be \"anthropic\", \"openai\" or \"litellm\"")
        );
        assert_eq!(UsageFormat::parse("openai").unwrap(), UsageFormat::Openai);
    }

    /// A real Claude Haiku call through `claude -p --output-format json`
    /// (round-2 simulation, persona 5), as Anthropic returned its usage.
    fn real_anthropic_usage() -> Value {
        json!({
            "input_tokens": 2,
            "cache_creation_input_tokens": 12324,
            "cache_read_input_tokens": 14494,
            "output_tokens": 5,
            "output_tokens_details": {"thinking_tokens": 0},
            "server_tool_use": {"web_search_requests": 0, "web_fetch_requests": 0},
            "service_tier": "standard",
            "cache_creation": {"ephemeral_1h_input_tokens": 12324, "ephemeral_5m_input_tokens": 0},
            "inference_geo": "global",
            "iterations": [{
                "type": "message",
                "input_tokens": 2,
                "output_tokens": 5,
                "cache_read_input_tokens": 14494,
                "cache_creation_input_tokens": 12324,
                "cache_creation": {"ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 12324}
            }],
            "speed": "standard"
        })
    }

    #[test]
    fn a_real_anthropic_usage_object_of_today_is_read() {
        let got = read(UsageFormat::Anthropic, &real_anthropic_usage()).unwrap();
        let tokens = &got.tokens;
        assert_eq!(tokens.input, Some(2));
        assert_eq!(tokens.output, Some(5));
        assert_eq!(tokens.cache_read, Some(14494));
        assert_eq!(kind(tokens, "cache_write_1h"), Some(12324));
        assert_eq!(kind(tokens, "cache_write_5m"), Some(0));
        assert_eq!(kind(tokens, "web_search"), Some(0));
        // The one "message" iteration is the top-level counts again.
        assert!(got.other_model_calls.is_empty());
    }

    #[test]
    fn anthropic_thinking_tokens_stay_inside_output() {
        let tokens = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 10, "output_tokens": 900,
                    "output_tokens_details": {"thinking_tokens": 700}}),
        )
        .unwrap();
        assert_eq!(tokens.output, Some(900));
        assert!(tokens.other.is_empty(), "{:?}", tokens.other);
    }

    #[test]
    fn fields_anthropic_adds_later_are_left_as_they_came() {
        let tokens = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 10, "output_tokens": 5,
                    "some_future_field": {"nested": [1, 2]}, "another": "text",
                    "input_tokens_details": {"something_new": 3}}),
        )
        .unwrap();
        assert_eq!((tokens.input, tokens.output), (Some(10), Some(5)));
        assert!(tokens.other.is_empty(), "{:?}", tokens.other);
    }

    #[test]
    fn a_compaction_iteration_is_counted_on_top_of_the_message() {
        // Anthropic's own example: the top-level counts leave the
        // compaction step out.
        let tokens = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 23000, "output_tokens": 1000, "iterations": [
                {"type": "compaction", "input_tokens": 180_000, "output_tokens": 3500,
                 "cache_read_input_tokens": 40},
                {"type": "message", "input_tokens": 23000, "output_tokens": 1000}
            ]}),
        )
        .unwrap();
        assert_eq!(tokens.input, Some(203_000));
        assert_eq!(tokens.output, Some(4500));
        assert_eq!(tokens.cache_read, Some(40));

        // Compaction on demand: the top level is zero, the step is all.
        let on_demand = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 0, "output_tokens": 0, "iterations": [
                {"type": "compaction", "input_tokens": 144, "output_tokens": 276}]}),
        )
        .unwrap();
        assert_eq!((on_demand.input, on_demand.output), (Some(144), Some(276)));
    }

    #[test]
    fn an_advisor_iteration_is_a_call_of_its_own_model() {
        let got = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 1760, "cache_read_input_tokens": 412,
                    "cache_creation_input_tokens": 0, "output_tokens": 531, "iterations": [
                {"type": "message", "input_tokens": 412, "cache_read_input_tokens": 0,
                 "cache_creation_input_tokens": 0, "output_tokens": 89},
                {"type": "advisor_message", "model": "claude-opus-5-5", "input_tokens": 823,
                 "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0, "output_tokens": 1612},
                {"type": "message", "input_tokens": 1348, "cache_read_input_tokens": 412,
                 "cache_creation_input_tokens": 0, "output_tokens": 442}
            ]}),
        )
        .unwrap();
        assert_eq!(got.tokens.input, Some(1760));
        assert_eq!(got.tokens.output, Some(531));
        assert_eq!(got.other_model_calls.len(), 1);
        let advisor = got.other_model_calls.first().unwrap();
        assert_eq!(advisor.kind, "advisor_message");
        assert_eq!(advisor.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(advisor.tokens.input, Some(823));
        assert_eq!(advisor.tokens.output, Some(1612));
        assert_eq!(advisor.tokens.cache_write, Some(0));

        let broken = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 1, "output_tokens": 1, "iterations": [
                {"type": "compaction", "output_tokens": 3}]}),
        )
        .unwrap_err();
        assert!(
            broken
                .0
                .contains("usage.iterations[0].input_tokens is missing"),
            "{broken}"
        );
        let not_a_list = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 1, "output_tokens": 1, "iterations": {"type": "message"}}),
        )
        .unwrap_err();
        assert!(not_a_list.0.contains("must be a list"), "{not_a_list}");
    }

    /// `LiteLLM`'s object for a Claude call with prompt caching, as its
    /// Anthropic transformation builds it.
    fn litellm_usage() -> Value {
        json!({
            "prompt_tokens": 2100,
            "completion_tokens": 300,
            "total_tokens": 2400,
            "prompt_tokens_details": {
                "cached_tokens": 1800,
                "cache_creation_tokens": 200,
                "cache_creation_token_details": {
                    "ephemeral_5m_input_tokens": 150, "ephemeral_1h_input_tokens": 50
                },
                "text_tokens": 100
            },
            "completion_tokens_details": {"reasoning_tokens": 40},
            "cache_creation_input_tokens": 200,
            "cache_read_input_tokens": 1800,
            "server_tool_use": {"web_search_requests": 1},
            "service_tier": "batch",
            "inference_geo": "us"
        })
    }

    #[test]
    fn a_litellm_usage_object_is_read_in_either_format() {
        let litellm = read(UsageFormat::Litellm, &litellm_usage()).unwrap();
        assert_eq!(litellm.tokens.input, Some(100));
        assert_eq!(litellm.tokens.cache_read, Some(1800));
        assert_eq!(litellm.tokens.output, Some(300));
        assert_eq!(litellm.tokens.cache_write, None);
        assert_eq!(kind(&litellm.tokens, "cache_write_5m"), Some(150));
        assert_eq!(kind(&litellm.tokens, "cache_write_1h"), Some(50));
        assert_eq!(kind(&litellm.tokens, "web_search"), Some(1));
        assert_eq!(
            litellm.signals.get("service_tier").map(String::as_str),
            Some("batch")
        );
        assert_eq!(
            litellm.signals.get("cloud.region").map(String::as_str),
            Some("us")
        );
        // Sent as OpenAI's, LiteLLM's object is recognised.
        let openai = read(UsageFormat::Openai, &litellm_usage()).unwrap();
        assert_eq!(openai, litellm);
        assert_eq!(UsageFormat::parse("litellm").unwrap(), UsageFormat::Litellm);

        // Only the top-level fields, as an older LiteLLM sends them.
        let plain = tokens_read(
            UsageFormat::Litellm,
            &json!({"prompt_tokens": 1000, "completion_tokens": 10,
                    "cache_creation_input_tokens": 300, "cache_read_input_tokens": 600}),
        )
        .unwrap();
        assert_eq!(
            (plain.input, plain.cache_read, plain.cache_write),
            (Some(100), Some(600), Some(300))
        );
        let uneven = read(
            UsageFormat::Litellm,
            &json!({"prompt_tokens": 1000, "completion_tokens": 10,
                    "cache_creation_input_tokens": 300,
                    "prompt_tokens_details": {"cache_creation_token_details": {"ephemeral_5m_input_tokens": 1}}}),
        )
        .unwrap_err();
        assert!(uneven.0.contains("adds up to 1"), "{uneven}");
        let too_many = read(
            UsageFormat::Litellm,
            &json!({"prompt_tokens": 10, "completion_tokens": 1, "cache_read_input_tokens": 11}),
        )
        .unwrap_err();
        assert!(
            too_many.0.contains("is more than usage.prompt_tokens"),
            "{too_many}"
        );
    }

    #[test]
    fn a_litellm_advisor_step_is_a_call_of_its_own_model() {
        let got = read(
            UsageFormat::Litellm,
            &json!({"prompt_tokens": 500, "completion_tokens": 50, "iterations": [
                {"type": "compaction", "input_tokens": 400, "output_tokens": 40},
                {"type": "message", "input_tokens": 100, "output_tokens": 10},
                {"type": "advisor_message", "model": "claude-opus-5-5",
                 "input_tokens": 70, "output_tokens": 7}
            ]}),
        )
        .unwrap();
        // LiteLLM's counts already hold the compaction step.
        assert_eq!(got.tokens.input, Some(500));
        assert_eq!(got.other_model_calls.len(), 1);
        assert_eq!(
            got.other_model_calls.first().unwrap().tokens.input,
            Some(70)
        );
    }

    #[test]
    fn openrouters_cost_is_kept_and_a_runs_totals_count() {
        let got = read(
            UsageFormat::Openai,
            &json!({"prompt_tokens": 194, "completion_tokens": 2, "total_tokens": 196,
                    "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 100},
                    "cost": 0.000_95, "is_byok": false,
                    "cost_details": {"upstream_inference_cost": null}}),
        )
        .unwrap();
        assert_eq!(got.tokens.input, Some(94));
        assert_eq!(got.tokens.cache_write, Some(100));
        assert_eq!(got.reported_cost.unwrap().as_f64(), Some(0.000_95));
        let negative = read(
            UsageFormat::Openai,
            &json!({"prompt_tokens": 1, "completion_tokens": 1, "cost": -1}),
        )
        .unwrap();
        assert_eq!(negative.reported_cost, None);

        // A multi-turn run: the native fields are the last turn only.
        let run = tokens_read(
            UsageFormat::Openai,
            &json!({"prompt_tokens": 300, "completion_tokens": 20,
                    "prompt_tokens_details": {"cached_tokens": 200},
                    "deferred_tools_details": {"turns": 3, "prompt_tokens": 900,
                        "completion_tokens": 70, "total_tokens": 970}}),
        )
        .unwrap();
        assert_eq!(
            (run.input, run.cache_read, run.output),
            (Some(700), Some(200), Some(70))
        );
    }

    #[test]
    fn openrouters_responses_run_is_read_from_its_documented_object() {
        // OpenRouter's usage accounting page, "Deferred-Tools Usage", as it
        // stands: prompt_tokens and completion_tokens on every API.
        let got = read(
            UsageFormat::Openai,
            &json!({"input_tokens": 1300,
                    "input_tokens_details": {"cached_tokens": 900, "cache_write_tokens": 300},
                    "output_tokens": 60, "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": 1360, "cost": 0.012, "is_byok": false,
                    "deferred_tools_details": {"turns": 2, "prompt_tokens": 2300,
                        "completion_tokens": 100, "total_tokens": 2400}}),
        )
        .unwrap();
        assert_eq!(
            (
                got.tokens.input,
                got.tokens.cache_read,
                got.tokens.cache_write,
                got.tokens.output
            ),
            (Some(1100), Some(900), Some(300), Some(100))
        );
        assert_eq!(got.reported_cost.unwrap().as_f64(), Some(0.012));
        // The names of the Responses shape inside it are read too.
        let own_names = tokens_read(
            UsageFormat::Openai,
            &json!({"input_tokens": 10, "output_tokens": 1,
                    "deferred_tools_details": {"input_tokens": 30, "output_tokens": 4}}),
        )
        .unwrap();
        assert_eq!((own_names.input, own_names.output), (Some(30), Some(4)));
        let missing = read(
            UsageFormat::Openai,
            &json!({"input_tokens": 10, "output_tokens": 1,
                    "deferred_tools_details": {"turns": 2, "completion_tokens": 4}}),
        )
        .unwrap_err();
        assert!(
            missing
                .0
                .contains("deferred_tools_details.prompt_tokens is missing"),
            "{}",
            missing.0
        );
    }

    #[test]
    fn openrouters_anthropic_run_counts_every_turn() {
        // The last turn: 100 fresh input, 900 read, 300 written, 60 out.
        // The run: 2,300 prompt tokens and 100 completion tokens.
        let got = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 100, "cache_read_input_tokens": 900,
                    "cache_creation_input_tokens": 300, "output_tokens": 60,
                    "cost": 0.0041,
                    "deferred_tools_details": {"turns": 2, "prompt_tokens": 2300,
                        "completion_tokens": 100, "total_tokens": 2400}}),
        )
        .unwrap();
        assert_eq!(
            (
                got.tokens.input,
                got.tokens.cache_read,
                got.tokens.cache_write,
                got.tokens.output
            ),
            (Some(1100), Some(900), Some(300), Some(100))
        );
        assert_eq!(got.reported_cost.unwrap().as_f64(), Some(0.0041));
        // Cache writes told by length count toward the last turn too.
        let by_length = tokens_read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 100, "cache_creation_input_tokens": 300,
                    "cache_creation": {"ephemeral_5m_input_tokens": 100,
                                       "ephemeral_1h_input_tokens": 200},
                    "output_tokens": 60,
                    "deferred_tools_details": {"prompt_tokens": 400, "completion_tokens": 60}}),
        )
        .unwrap();
        assert_eq!((by_length.input, by_length.output), (Some(100), Some(60)));
        let less = read(
            UsageFormat::Anthropic,
            &json!({"input_tokens": 100, "cache_read_input_tokens": 900, "output_tokens": 60,
                    "deferred_tools_details": {"prompt_tokens": 999, "completion_tokens": 60}}),
        )
        .unwrap_err();
        assert!(less.0.contains("(999) is less than"), "{}", less.0);
    }
}
