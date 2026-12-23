//! `tc submit`: sends every open session as token entries, one per session
//! with its messages, then submits the window they fall in. With a service
//! token (`tc_svc_…`, as in CI) the messages are reported as the token's
//! creator and nothing is submitted.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::value::RawValue;
use tokencontroller_core::{
    DateRange, Money, Record, Submit, TagName, TagValue, Tags, TokenCounts,
};

use crate::app::App;
use crate::context::PERSON;
use crate::error::{Error, Result};
use crate::log::{SessionView, Status};
use crate::output::{self, decimal, percent, utc};

/// A token entry as the service takes it: one session record with its
/// messages (Reference: Token entry schema).
#[derive(Debug, Serialize)]
pub struct TokenEntry {
    pub local_id: String,
    pub session_id: String,
    pub agent_harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// The provider the agent reported; never guessed from the model name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub model: String,
    pub started_at: String,
    pub ended_at: String,
    pub tokens: TokenCounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported_cost: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub facts: Facts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub tags: BTreeMap<String, String>,
    pub signals: EntrySignals,
    pub messages: Vec<EntryMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<EntrySplit>,
}

#[derive(Debug, Serialize, Default)]
pub struct Facts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagents: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_touched: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

#[derive(Debug, Serialize, Default)]
pub struct EntrySignals {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_type: Option<String>,
    /// Keys found in prompts, the session title and the pull request
    /// title. Only the keys, never the text.
    pub keys: Vec<String>,
    pub config: BTreeMap<String, String>,
    /// Every other signal, by name, such as `organization.id`: the sign-in
    /// recorded at session start, which the service's shipped sign-in rule
    /// reads.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct EntryMessage {
    pub message_id: String,
    pub at: String,
    pub model: String,
    pub tokens: TokenCounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported_cost: Option<Box<RawValue>>,
}

#[derive(Debug, Serialize)]
pub struct EntrySplit {
    pub fraction: String,
    pub tags: BTreeMap<String, String>,
}

/// A decimal amount as a JSON number, written exactly as the digits.
fn number(amount: Money) -> Option<Box<RawValue>> {
    RawValue::from_string(nano_decimal(amount.nanos())).ok()
}

/// All nine decimals, trailing zeros removed: `0.031`, `12`.
fn nano_decimal(nanos: i64) -> String {
    let sign = if nanos.is_negative() { "-" } else { "" };
    let magnitude = nanos.unsigned_abs();
    let whole = magnitude.checked_div(1_000_000_000).unwrap_or(0);
    let fraction = magnitude.checked_rem(1_000_000_000).unwrap_or(0);
    if fraction == 0 {
        return format!("{sign}{whole}");
    }
    let digits = format!("{fraction:09}");
    format!("{sign}{whole}.{}", digits.trim_end_matches('0'))
}

fn plain(tags: &Tags) -> BTreeMap<String, String> {
    tags.iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// The token entry of a session as it is sent. The tags given with the run
/// and the tags set by hand go in `feature`, `project` and `tags`, where
/// they win over every rule; a split by hand goes in `splits`.
pub fn token_entry(session: &SessionView) -> TokenEntry {
    let signals = &session.signals;
    let hand: Tags = session
        .hand_split
        .as_ref()
        .filter(|split| split.parts.len() == 1)
        .and_then(|split| split.parts.first().map(|part| part.tags.clone()))
        .unwrap_or_default();
    let mut tags = plain(&session.tags);
    tags.extend(plain(&hand));
    let feature = tags.remove(TagName::feature().as_str());
    let project = tags.remove(TagName::project().as_str());
    let splits: Vec<EntrySplit> = session
        .hand_split
        .as_ref()
        .filter(|split| split.parts.len() > 1)
        .map(|split| {
            let weights: Vec<u64> = split.parts.iter().map(|part| part.weight).collect();
            split
                .parts
                .iter()
                .zip(crate::log::part_fractions(&weights))
                .map(|(part, fraction)| EntrySplit {
                    fraction,
                    tags: plain(&part.tags),
                })
                .collect()
        })
        .unwrap_or_default();
    TokenEntry {
        local_id: crate::app::entry_id(session),
        session_id: session.session_id.clone(),
        agent_harness: session.harness.name().to_owned(),
        agent_name: None,
        provider: session.model.provider.clone(),
        model: session.model.model.clone(),
        started_at: utc(session.started_at),
        ended_at: utc(session.ended_at),
        tokens: session.tokens.clone(),
        reported_cost: session.reported_cost.and_then(number),
        summary: session.summary.clone(),
        facts: Facts {
            turns: session.facts.turns,
            tool_calls: session.facts.tool_calls,
            retries: session.facts.retries,
            duration_seconds: session.facts.duration_seconds,
            subagents: session.facts.subagents,
            files_touched: session.facts.files_touched,
            result: session.facts.result.clone(),
        },
        feature,
        project,
        tags,
        signals: EntrySignals {
            branch: signals.branch.clone(),
            working_directory: signals.resource.get("working_directory").cloned(),
            repository: signals.repository.clone(),
            pull_request: signals
                .resource
                .get("pull_request")
                .and_then(|number| number.parse().ok()),
            pull_request_title: signals.pull_request_title.clone(),
            subagent_type: session.subagent_types.first().cloned(),
            keys: signals.prompt_keys.clone(),
            config: signals.config.clone(),
            other: signals.other.clone(),
        },
        messages: session
            .messages
            .iter()
            .map(|message| EntryMessage {
                message_id: message.message_id.clone(),
                at: utc(message.at),
                model: message.model.model.clone(),
                tokens: message.tokens.clone(),
                reported_cost: message.reported_cost.and_then(number),
            })
            .collect(),
        splits,
    }
}

/// Adds `--tag` and `--signal` values to this run.
fn name_run(app: &mut App<'_>, tags: &[String], signals: &[String]) -> Result<()> {
    for pair in tags {
        let (name, value) = super::name_value(pair)
            .filter(|(_, value)| !value.is_empty())
            .ok_or_else(|| {
                Error::usage(format!("{pair} is not NAME=VALUE, such as feature=KD-214"))
            })?;
        if !app.context.allows_tag(&name) {
            return Err(Error::usage(format!(
                "{name} is not on your organization's list of tag names"
            )));
        }
        app.run
            .tags
            .insert(TagName::new(&name)?, TagValue::new(&value)?);
    }
    for pair in signals {
        let (name, value) = super::name_value(pair)
            .filter(|(_, value)| !value.is_empty())
            .ok_or_else(|| {
                Error::usage(format!("{pair} is not NAME=VALUE, such as pull_request=12"))
            })?;
        app.run.set_signal(&name, &value)?;
    }
    Ok(())
}

pub fn run(app: &mut App<'_>, tags: &[String], signals: &[String]) -> Result<()> {
    app.refresh_context(false)?;
    name_run(app, tags, signals)?;
    app.prepare()?;
    let state = app.fold()?;
    let currency = state.currency();
    let open: Vec<SessionView> = app
        .sessions_of(&state)?
        .into_iter()
        .filter(|session| session.status != Status::Submitted)
        .collect();
    let connection = app.connection();
    if open.is_empty() {
        return nothing_to_submit(app, connection.as_ref(), currency);
    }
    let Some(connection) = connection else {
        return Err(Error::usage(
            "tc is not connected to a service. Connect with tc connect URL, or report by hand with tc export --csv.",
        ));
    };
    let client = crate::api::Client::new(&connection.service, Some(connection.token.clone()));
    // In parts, well below what one call may carry. Each part the service
    // accepts is noted at once, so a failure later sends only the rest.
    for part in open.chunks(ENTRIES_PER_CALL) {
        let entries: Vec<TokenEntry> = part.iter().map(token_entry).collect();
        let saved = client.post_token_entries(&entries)?;
        // Named by the number tc lists sessions by.
        for (session, answer) in part.iter().zip(&saved) {
            if !answer.unknown_tags.is_empty() {
                eprintln!(
                    "tc: session {}: {} {} new, and counted as sent; someone with assign can add {} under Tags to give {} defaults",
                    session.number,
                    answer.unknown_tags.join(", "),
                    if answer.unknown_tags.len() == 1 {
                        "is"
                    } else {
                        "are"
                    },
                    if answer.unknown_tags.len() == 1 {
                        "it"
                    } else {
                        "them"
                    },
                    if answer.unknown_tags.len() == 1 {
                        "it"
                    } else {
                        "them"
                    },
                );
            }
        }
        for session in part {
            app.mark_sent(session)?;
        }
    }
    if connection.is_service_token() {
        // A service token reports and never submits: what it sent is done.
        let window = window_of(&open, app.today())?;
        app.record(
            Record::Submit(Submit {
                person: TagValue::new(PERSON)?,
                window,
            }),
            None,
        )?;
    } else {
        submit_window(app, &client)?;
    }
    let window = window_of(&open, app.today())?;

    let mut total = Money::zero(currency);
    let mut on_features = Money::zero(currency);
    for session in &open {
        if let Some(cost) = session.cost {
            total = total.checked_add(cost)?;
        }
        on_features = on_features.checked_add(session.on_features())?;
    }
    let share = percent(on_features.nanos(), total.nanos());
    let what = if connection.is_service_token() {
        "reported"
    } else {
        "submitted"
    };
    if app.json {
        return output::json(
            app.out,
            &serde_json::json!({
                "submitted": open.len(),
                "cost": decimal(total),
                "currency": currency.code(),
                "share_on_features_percent": share,
                "from": window.from.to_string(),
                "to": window.to.to_string(),
            }),
        );
    }
    writeln!(
        app.out,
        "{what} · {} · {} · {share}% on features",
        output::counted(u64::try_from(open.len()).unwrap_or(u64::MAX), "session"),
        output::display(total)
    )?;
    Ok(())
}

/// Submits up to today. The service picks the window: from the last
/// submit, or, when today is already submitted and something arrived or
/// changed since, that window again. When nothing did, everything sent is
/// inside a submission already. The submission is recorded on this machine
/// only once the service has it.
fn submit_window(app: &mut App<'_>, client: &crate::api::Client) -> Result<()> {
    let today = app.today();
    match client.post_submission(&today.to_string()) {
        Ok(answer) => {
            let window = match (
                answer.from.as_deref().and_then(output::parse_date),
                answer.to.as_deref().and_then(output::parse_date),
            ) {
                (Some(from), Some(to)) => DateRange::new(from, to).ok(),
                _ => None,
            }
            .unwrap_or_else(|| DateRange::day(today));
            let mut recorded = app.record(
                Record::Submit(Submit {
                    person: TagValue::new(PERSON)?,
                    window,
                }),
                None,
            )?;
            if let Some(id) = answer.id {
                // The service's id, so later context reads name the same
                // submit.
                recorded.id = tokencontroller_core::EventId::new(&format!("submission-{id}"))
                    .unwrap_or(recorded.id);
            }
        }
        Err(Error::Service { status: 409, .. }) => {}
        Err(error) => return Err(error),
    }
    app.context_is_stale()?;
    // The service's submissions as they are now: they say what is covered.
    app.refresh_context(true)
}

/// How many sessions go in one call to the token entries endpoint.
const ENTRIES_PER_CALL: usize = 100;

/// The window a submit covers: from the first day of the open sessions to
/// today.
fn window_of(open: &[SessionView], today: time::Date) -> Result<DateRange> {
    let from = open
        .iter()
        .map(|session| session.started_at.date())
        .min()
        .unwrap_or(today)
        .min(today);
    DateRange::new(from, today).map_err(|error| Error::Data(error.to_string()))
}

/// No open sessions. Signed in as a person, `tc` still submits today, so
/// the service knows there was nothing to add.
fn nothing_to_submit(
    app: &mut App<'_>,
    connection: Option<&crate::app::Connection>,
    currency: tokencontroller_core::Currency,
) -> Result<()> {
    let connection = connection.filter(|connection| !connection.is_service_token());
    if let Some(connection) = connection {
        let client = crate::api::Client::new(&connection.service, Some(connection.token.clone()));
        submit_window(app, &client)?;
    }
    if app.json {
        return output::json(
            app.out,
            &serde_json::json!({"submitted": 0, "cost": "0.00", "currency": currency.code(), "share_on_features_percent": 0}),
        );
    }
    if connection.is_some() {
        writeln!(app.out, "submitted · nothing to add")?;
    } else {
        writeln!(app.out, "Nothing to submit: there are no open sessions.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_go_out_as_exact_numbers() {
        assert_eq!(nano_decimal(31_000_000), "0.031");
        assert_eq!(nano_decimal(12_000_000_000), "12");
        assert_eq!(nano_decimal(-1_500_000_000), "-1.5");
        assert_eq!(nano_decimal(1), "0.000000001");
        let usd = Money::from_nanos(31_000_000, tokencontroller_core::Currency::USD);
        assert_eq!(number(usd).unwrap().get(), "0.031");
    }

    #[test]
    fn the_window_runs_from_the_first_open_session_to_today() {
        let today = time::macros::date!(2026 - 10 - 19);
        assert_eq!(window_of(&[], today).unwrap(), DateRange::day(today));
    }

    use crate::log::Run;

    fn folded(run: &Run) -> (tempfile::TempDir, Vec<SessionView>) {
        let (dir, _state, views) =
            crate::log::fixtures::folded(run, &crate::context::Context::default(), false);
        (dir, views)
    }

    #[test]
    fn entries_carry_the_run_tags_the_rule_free_feature_and_the_hand_split() {
        let run = Run {
            tags: Tags::parse(["purpose=code-review", "project=shop"]).unwrap(),
            ..Run::default()
        };
        let (_dir, views) = folded(&run);
        let s1 = token_entry(&views[0]);
        assert_eq!(s1.agent_harness, "claude-code");
        assert_eq!(s1.provider, None);
        assert_eq!(
            s1.tags.get("purpose").map(String::as_str),
            Some("code-review")
        );
        assert_eq!(s1.project.as_deref(), Some("shop"));
        // The rule's feature is the service's to find again.
        assert_eq!(s1.feature, None);
        assert!(s1.splits.is_empty());
        assert_eq!(
            s1.tokens.get(&tokencontroller_core::TokenKind::INPUT),
            2_000_000
        );
        assert_eq!(s1.messages.len(), 2);
        assert_eq!(s1.reported_cost.unwrap().get(), "1");
        assert_eq!(s1.summary.as_deref(), Some("Fix checkout"));
        let s3 = token_entry(&views[2]);
        assert_eq!(s3.splits.len(), 2);
        assert_eq!(s3.splits[0].fraction, "0.6");
        assert_eq!(
            s3.splits[0].tags.get("feature").map(String::as_str),
            Some("KD-9")
        );
        assert_eq!(s3.splits[1].fraction, "0.4");
        assert_eq!(s3.feature, None);
        assert_eq!(s3.facts.turns, Some(3));
        let json = serde_json::to_value(&s3).unwrap();
        assert_eq!(json["reported_cost"], serde_json::json!(0.5));
        assert_eq!(json["splits"][0]["fraction"], "0.6");
        assert!(json.get("feature").is_none());
    }

    #[test]
    fn signals_go_out_under_the_server_s_names() {
        let mut run = Run::default();
        run.set_signal("repository", "github.com/kestrel/ops")
            .unwrap();
        run.set_signal("pull_request", "12").unwrap();
        run.set_signal("pull_request_title", "KD-300: tidy the cart")
            .unwrap();
        let (_dir, views) = folded(&run);
        let signals = token_entry(&views[0]).signals;
        assert_eq!(signals.repository.as_deref(), Some("kestrel/ops"));
        assert_eq!(signals.pull_request, Some(12));
        assert_eq!(
            signals.pull_request_title.as_deref(),
            Some("KD-300: tidy the cart")
        );
        assert_eq!(signals.branch.as_deref(), Some("KD-214-fix"));
        assert_eq!(signals.working_directory.as_deref(), Some("/w"));
        assert!(signals.keys.contains(&"KD-300".to_owned()));
        let json = serde_json::to_value(&signals).unwrap();
        assert!(json.get("subagent_type").is_none());
        assert_eq!(json["pull_request"], 12);
        assert_eq!(json["organization.id"], "org-file");
    }

    #[test]
    fn the_sign_in_and_the_reported_provider_go_out_and_nothing_is_guessed() {
        let (_dir, views) = folded(&Run::default());
        let s1 = serde_json::to_value(token_entry(&views[0])).unwrap();
        // Claude Code's file names no provider, so none is sent.
        assert!(s1.get("provider").is_none());
        let s3 = views
            .iter()
            .find(|view| view.session_id == "s3")
            .map(token_entry)
            .unwrap();
        assert_eq!(s3.provider.as_deref(), Some("anthropic"));
        let json = serde_json::to_value(&s3.signals).unwrap();
        // The session file's sign-in wins over a recorded one; the rest of
        // the recorded signals go out as they came.
        assert_eq!(json["organization.id"], "org-file-3");
        assert_eq!(json["sign_in"], "claude.ai");
        assert!(json.get("provider").is_none());
        // A recorded signal named like a field of its own never goes out
        // as a second key of that name, which the service would refuse.
        let text = serde_json::to_string(&s3.signals).unwrap();
        assert_eq!(text.matches("\"keys\"").count(), 1, "{text}");
        assert_eq!(text.matches("\"branch\"").count(), 1, "{text}");
        assert_ne!(json["branch"], "elsewhere");
    }

    #[test]
    fn the_window_starts_with_the_first_open_session() {
        let (_dir, views) = folded(&Run::default());
        let today = time::macros::date!(2026 - 10 - 19);
        let window = window_of(&views, today).unwrap();
        assert_eq!(
            window,
            DateRange::new(time::macros::date!(2026 - 04 - 12), today).unwrap()
        );
        let earlier = time::macros::date!(2026 - 01 - 01);
        assert_eq!(window_of(&views, earlier).unwrap(), DateRange::day(earlier));
    }
}
