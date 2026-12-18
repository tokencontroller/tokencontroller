//! What this machine knows about the person's organization: its name, the
//! tag values and attributes, the organization's rules and the person's
//! own, the price table, the cutoff and the submissions. Connected, it
//! comes from the service (`GET /api/v1/me/context`, read by
//! [`ServiceContext`]); local, there is none, and only the rules and
//! splits on this machine apply.
//!
//! Rules, tag values and attributes become the core's own records, so the
//! machine and the service fold the same log the same way (ADR 0010).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::{
    Approval, AttributeValue, ContractKind, ContractTerms, Currency, Decision, Event, Money,
    PersonAttribute, PriceAttribute, PriceRow, PriceSource, Record, Rule, Scope, Signal, Submit,
    TagName, TagValue, TagValueRecord, Tags, TextPattern, Then, TokenKind,
};

use crate::error::{Error, Result};

/// The person in the log on this machine. The service knows who the person
/// is from the token, so the name never leaves the machine.
pub const PERSON: &str = "me";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Context {
    #[serde(default)]
    pub organization: Option<Organization>,
    #[serde(default)]
    pub person: Option<Person>,
    /// The tag names the organization uses besides the built-in ones.
    #[serde(default)]
    pub tag_names: Vec<String>,
    /// Every tag value on record, with its defaults.
    #[serde(default)]
    pub tag_values: Vec<TagValueRecord>,
    #[serde(default)]
    pub attribute_values: Vec<AttributeValue>,
    /// The person's own attributes, such as their team.
    #[serde(default)]
    pub attributes: Vec<PersonAttribute>,
    /// The organization's rules.
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// The person's own rules, in order. They run after the organization's.
    #[serde(default)]
    pub my_rules: Vec<Rule>,
    /// The price table in force, in the organization's currency.
    #[serde(default)]
    pub price_table: Vec<PriceLine>,
    /// The organization's cutoff date, such as `2026-09-30`.
    #[serde(default)]
    pub cutoff: Option<String>,
    /// The person's submissions.
    #[serde(default)]
    pub submissions: Vec<SubmissionLine>,
    /// An org manager asked everyone to submit before the cutoff moves.
    #[serde(default)]
    pub asked_to_submit: Option<AskedToSubmit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Organization {
    pub name: String,
    #[serde(default)]
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// One row of the price table as the service writes it: the price as a
/// decimal string and the date as `2026-01-01`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PriceLine {
    pub provider: String,
    pub model: String,
    pub kind: TokenKind,
    pub per_million: String,
    pub valid_from: String,
    #[serde(default)]
    pub source: Option<PriceSource>,
    /// The contract whose own price this is.
    #[serde(default)]
    pub contract: Option<String>,
    /// The attribute value a person must hold, as `team: platform`.
    #[serde(default)]
    pub attribute: Option<String>,
}

/// A submission as the service lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubmissionLine {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AskedToSubmit {
    /// The date the cutoff moves to, such as `2026-09-30`.
    pub cutoff: String,
    #[serde(default)]
    pub asked_by: Option<String>,
}

impl Context {
    /// The currency figures are folded in: the organization's, or US
    /// dollars with none. A service's price table is in US dollars, so a
    /// context read from a service says US dollars.
    pub fn currency(&self) -> Currency {
        self.organization
            .as_ref()
            .and_then(|organization| organization.currency.as_deref())
            .and_then(|code| Currency::new(code).ok())
            .unwrap_or(Currency::USD)
    }

    /// Whether a tag name may be set: built-in names always, others only if
    /// the organization lists them. With no organization, any name the core
    /// takes.
    pub fn allows_tag(&self, name: &str) -> bool {
        let Ok(name) = tokencontroller_core::TagName::new(name) else {
            return false;
        };
        name.is_built_in()
            || self.organization.is_none()
            || self
                .tag_names
                .iter()
                .any(|allowed| allowed == name.as_str())
    }

    /// The price table as events, in `currency`.
    pub fn price_events(&self, currency: Currency) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        for (index, line) in self.price_table.iter().enumerate() {
            let per_million = Money::parse(&line.per_million, currency)?;
            let valid_from = crate::output::parse_date(&line.valid_from).ok_or_else(|| {
                Error::Data(format!(
                    "the price table row for {} has no date: {}",
                    line.model, line.valid_from
                ))
            })?;
            let row = PriceRow {
                provider: line.provider.clone(),
                model: line.model.clone(),
                kind: line.kind.clone(),
                per_million,
                valid_from,
                source: line.source.unwrap_or(PriceSource::Managed),
                contract: line
                    .contract
                    .as_deref()
                    .map(TagValue::new)
                    .transpose()
                    .map_err(|error| Error::Data(format!("price row contract: {error}")))?,
                attribute: line.attribute.as_deref().map(price_attribute).transpose()?,
            };
            events.push(Event::new(
                &format!("price-{index}"),
                OffsetDateTime::UNIX_EPOCH,
                Record::PriceRow(row),
            )?);
        }
        Ok(events)
    }

    /// The person's submissions as events: a submit each, and the decision
    /// where one was made.
    pub fn submission_events(&self) -> Result<Vec<Event>> {
        let person = tokencontroller_core::TagValue::new(PERSON)?;
        let mut events = Vec::new();
        for line in &self.submissions {
            let (Some(from), Some(to)) = (
                crate::output::parse_date(&line.from),
                crate::output::parse_date(&line.to),
            ) else {
                continue;
            };
            let Ok(window) = tokencontroller_core::DateRange::new(from, to) else {
                continue;
            };
            // Recorded at the start of its window, so the fold sees it
            // whatever day it is; a later submit by hand comes after it.
            let at = from.midnight().assume_utc();
            events.push(Event::new(
                &format!("submission-{}", line.id),
                at,
                Record::Submit(Submit {
                    person: person.clone(),
                    window,
                }),
            )?);
            let decision = match line.status.as_deref() {
                Some("approved") => Some(Decision::Approved),
                Some("rejected") => Some(Decision::Rejected {
                    reason: line.reason.clone().unwrap_or_default(),
                }),
                _ => None,
            };
            if let Some(decision) = decision {
                events.push(Event::new(
                    &format!("approval-{}", line.id),
                    at.saturating_add(time::Duration::seconds(1)),
                    Record::Approval(Approval {
                        submission: tokencontroller_core::EventId::new(&format!(
                            "submission-{}",
                            line.id
                        ))?,
                        decision,
                    }),
                )?);
            }
        }
        Ok(events)
    }
}

impl From<tokencontroller_core::EventIdError> for Error {
    fn from(error: tokencontroller_core::EventIdError) -> Self {
        Self::Data(error.to_string())
    }
}

/// `GET /me/context` exactly as the service answers it: the schema
/// `Context` of the service's OpenAPI document. What the service marks
/// required is required here too, so a fake service that drifts from the
/// real one fails in the tests as it would for a person. The end-to-end
/// test against the real service (`tests/real_service.rs`) reads the real
/// answer with this.
#[derive(Debug, Clone, Deserialize)]
pub struct ServiceContext {
    pub organization: ServiceOrganization,
    /// The person, as the tag value `person`: their email address.
    pub person: String,
    #[serde(default)]
    pub cutoff: Option<String>,
    /// The organization's rules and the person's own.
    pub rules: Vec<ServiceRule>,
    pub names: Vec<ServiceName>,
    pub tag_values: Vec<ServiceTagValue>,
    pub attribute_values: Vec<ServiceAttributeValue>,
    /// The person's attributes today, by name.
    pub attributes: BTreeMap<String, String>,
    pub price_table: Vec<ServicePriceRow>,
    #[serde(default)]
    pub submissions: Vec<ServiceSubmission>,
    #[serde(default)]
    pub asked_to_submit: Option<ServiceSubmitRequest>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceOrganization {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceRule {
    pub name: String,
    /// `organization`, or the person's email address.
    pub scope: String,
    pub order: u32,
    pub signal: String,
    pub pattern: String,
    pub tag_name: String,
    /// A fixed key; without one the rule sets the key the pattern finds.
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceName {
    pub name: String,
    /// `tag` or `attribute`.
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceTagValue {
    pub name: String,
    pub key: String,
    pub defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub source_status: Option<String>,
    #[serde(default)]
    pub contract: Option<ServiceContractTerms>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceContractTerms {
    pub provider: String,
    /// `metered` or `flat`.
    pub kind: String,
    /// US dollars per month, as a decimal string.
    #[serde(default)]
    pub fee: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceAttributeValue {
    pub name: String,
    pub key: String,
    pub defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServicePriceRow {
    pub provider: String,
    pub model: String,
    pub kind: TokenKind,
    /// US dollars per million tokens, as a decimal string.
    pub price_per_million: String,
    pub valid_from: String,
    pub source: PriceSource,
    #[serde(default)]
    pub contract: Option<String>,
    #[serde(default)]
    pub attribute: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceSubmission {
    pub id: String,
    pub from: String,
    pub to: String,
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceSubmitRequest {
    /// The day to submit up to, `YYYY-MM-DD`.
    pub until: String,
    pub requested_by: String,
}

/// Reads what the service says into the core's records. Anything tc
/// cannot read is an error that names it, never a silent gap.
impl TryFrom<ServiceContext> for Context {
    type Error = Error;

    fn try_from(service: ServiceContext) -> Result<Self> {
        let me = TagValue::new(PERSON)?;
        let mut rules = Vec::new();
        let mut my_rules = Vec::new();
        for line in service.rules {
            let personal = line.scope != "organization";
            let rule = rule_of(&line, &me)?;
            if personal {
                my_rules.push(rule);
            } else {
                rules.push(rule);
            }
        }
        let tag_values = service
            .tag_values
            .into_iter()
            .map(tag_value_record)
            .collect::<Result<Vec<_>>>()?;
        let attribute_values = service
            .attribute_values
            .into_iter()
            .map(|value| {
                Ok(AttributeValue {
                    name: tag_name(&value.name)?,
                    key: tag_value(&value.key)?,
                    title: value.title,
                    defaults: tags_of(&value.defaults)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let attributes = service
            .attributes
            .iter()
            .map(|(name, key)| {
                Ok(PersonAttribute {
                    person: me.clone(),
                    name: tag_name(name)?,
                    key: tag_value(key)?,
                    from: None,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            organization: Some(Organization {
                name: service.organization.name,
                currency: Some(Currency::USD.code()),
            }),
            person: Some(Person {
                email: service.person,
                name: None,
            }),
            tag_names: service
                .names
                .into_iter()
                .filter(|name| name.kind == "tag")
                .map(|name| name.name)
                .collect(),
            tag_values,
            attribute_values,
            attributes,
            rules,
            my_rules,
            price_table: service
                .price_table
                .into_iter()
                .map(|row| PriceLine {
                    provider: row.provider,
                    model: row.model,
                    kind: row.kind,
                    per_million: row.price_per_million,
                    valid_from: row.valid_from,
                    source: Some(row.source),
                    contract: row.contract,
                    attribute: row.attribute,
                })
                .collect(),
            cutoff: service.cutoff,
            submissions: service
                .submissions
                .into_iter()
                .map(|line| SubmissionLine {
                    id: line.id,
                    from: line.from,
                    to: line.to,
                    status: Some(line.status),
                    reason: line.reason,
                })
                .collect(),
            asked_to_submit: service.asked_to_submit.map(|request| AskedToSubmit {
                cutoff: request.until,
                asked_by: Some(request.requested_by),
            }),
        })
    }
}

impl Context {
    /// Reads the service's answer to `GET /me/context`.
    pub fn from_service(text: &str) -> Result<Self> {
        let service: ServiceContext = serde_json::from_str(text)
            .map_err(|error| Error::Data(format!("the organization's context: {error}")))?;
        Self::try_from(service)
    }
}

fn tag_value_record(value: ServiceTagValue) -> Result<TagValueRecord> {
    Ok(TagValueRecord {
        name: tag_name(&value.name)?,
        key: tag_value(&value.key)?,
        title: value.title,
        description: value.description,
        source_id: value.source_id,
        source_status: value.source_status,
        defaults: tags_of(&value.defaults)?,
        contract: value
            .contract
            .map(|terms| contract_terms(&terms))
            .transpose()?,
    })
}

fn data(what: &str, error: impl std::fmt::Display) -> Error {
    Error::Data(format!("{what}: {error}"))
}

fn tag_name(name: &str) -> Result<TagName> {
    TagName::new(name).map_err(|error| data("tag name", error))
}

fn tag_value(key: &str) -> Result<TagValue> {
    TagValue::new(key).map_err(|error| data("tag value", error))
}

fn tags_of(map: &BTreeMap<String, String>) -> Result<Tags> {
    let mut tags = Tags::new();
    for (name, key) in map {
        tags.insert(tag_name(name)?, tag_value(key)?);
    }
    Ok(tags)
}

fn contract_terms(terms: &ServiceContractTerms) -> Result<ContractTerms> {
    let kind: ContractKind = serde_json::from_value(serde_json::Value::String(terms.kind.clone()))
        .map_err(|error| data("contract kind", error))?;
    Ok(ContractTerms {
        provider: terms.provider.clone(),
        kind,
        fee: terms
            .fee
            .as_deref()
            .map(|fee| Money::parse(fee, Currency::USD))
            .transpose()?,
        // Fee shares only divide a fee; a message's cost never needs them.
        fee_shares: None,
        fee_follows_all_usage: false,
    })
}

/// `team: platform` as the price table writes an attribute.
fn price_attribute(text: &str) -> Result<PriceAttribute> {
    let (name, key) = text
        .split_once(':')
        .ok_or_else(|| data("price row attribute", text))?;
    Ok(PriceAttribute {
        name: tag_name(name.trim())?,
        key: tag_value(key.trim())?,
    })
}

/// A rule as the service writes it, for the person on this machine.
fn rule_of(line: &ServiceRule, me: &TagValue) -> Result<Rule> {
    let name = tag_name(&line.tag_name)?;
    let then = match line.key.as_deref().filter(|key| !key.is_empty()) {
        Some(key) => Then::Tag {
            name,
            key: tag_value(key)?,
        },
        None => Then::KeyOf { name },
    };
    Ok(Rule {
        name: line.name.clone(),
        scope: if line.scope == "organization" {
            Scope::Organization
        } else {
            Scope::Person(me.clone())
        },
        order: line.order,
        signal: signal_of(&line.signal),
        pattern: TextPattern::new(&line.pattern)
            .map_err(|error| data(&format!("rule {}", line.name), error))?,
        then,
        contract: None,
    })
}

/// A signal by the word the service writes, such as `branch`,
/// `config:team` or `organization.id`.
pub fn signal_of(word: &str) -> Signal {
    let word = word.trim();
    match word {
        "branch" => Signal::Branch,
        "working_directory" => Signal::WorkingDirectory,
        "repository" => Signal::Repository,
        "pull_request_title" => Signal::PullRequestTitle,
        "subagent_type" => Signal::SubagentType,
        "prompt_keys" | "keys" => Signal::PromptKeys,
        "agent_name" => Signal::AgentName,
        _ => {
            if let Some(name) = word.strip_prefix("config:") {
                Signal::Config(name.trim().to_owned())
            } else if let Some(name) = word.strip_prefix("resource:") {
                Signal::Resource(name.trim().to_owned())
            } else {
                Signal::Named(word.strip_prefix("signal:").unwrap_or(word).to_owned())
            }
        }
    }
}

/// The word the service takes for a signal.
pub fn signal_text(signal: &Signal) -> String {
    match signal {
        Signal::Branch => "branch".to_owned(),
        Signal::WorkingDirectory => "working_directory".to_owned(),
        Signal::Repository => "repository".to_owned(),
        Signal::PullRequestTitle => "pull_request_title".to_owned(),
        Signal::SubagentType => "subagent_type".to_owned(),
        Signal::PromptKeys => "prompt_keys".to_owned(),
        Signal::AgentName => "agent_name".to_owned(),
        Signal::Config(name) => format!("config:{name}"),
        Signal::Resource(name) => format!("resource:{name}"),
        Signal::Named(name) => name.clone(),
    }
}

/// A rule as the service takes it (`PUT /me/rules`).
pub fn new_rule(rule: &Rule) -> serde_json::Value {
    let (tag_name, key) = match &rule.then {
        Then::Tag { name, key } => (name.to_string(), Some(key.to_string())),
        Then::KeyOf { name } => (name.to_string(), None),
    };
    serde_json::json!({
        "name": rule.name,
        "order": rule.order,
        "signal": signal_text(&rule.signal),
        "pattern": rule.pattern.as_str(),
        "tag_name": tag_name,
        "key": key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokencontroller_core::State;

    /// An answer of the service as it writes it (schema `Context`), with a
    /// field tc does not know yet.
    pub(crate) const SERVICE_JSON: &str = r#"{
        "organization": {"id": "6b657374-0000-4000-8000-000000000001", "name": "Kestrel Digital", "slug": "kestrel"},
        "person": "m.ortner@kestrel.example",
        "reporting_currency": "EUR",
        "cutoff": "2026-09-30",
        "rules": [
            {"id": "rul_1", "name": "key in branch", "scope": "organization", "order": 0, "signal": "branch", "pattern": "(?P<key>KD-\\d+)", "tag_name": "feature", "key": null, "recorded_at": "2026-01-01T00:00:00Z"},
            {"id": "rul_2", "name": "team sign-in", "scope": "organization", "order": 10, "signal": "organization.id", "pattern": "^kestrel-team$", "tag_name": "contract", "key": "claude-team", "recorded_at": "2026-01-01T00:00:00Z"},
            {"id": "rul_3", "name": "my spikes", "scope": "m.ortner@kestrel.example", "order": 0, "signal": "branch", "pattern": "spike", "tag_name": "purpose", "key": "learning", "recorded_at": "2026-01-01T00:00:00Z"}
        ],
        "names": [
            {"name": "feature", "kind": "tag", "built_in": true},
            {"name": "team", "kind": "tag", "built_in": false},
            {"name": "client", "kind": "tag", "built_in": false},
            {"name": "department", "kind": "attribute", "built_in": false}
        ],
        "tag_values": [
            {"id": "tv_1", "name": "feature", "key": "KD-1", "defaults": {"project": "storefront"}, "recorded_at": "2026-01-01T00:00:00Z", "title": "Checkout", "description": null, "source_id": null, "source_status": null, "contract": null},
            {"id": "tv_2", "name": "contract", "key": "claude-team", "defaults": {}, "recorded_at": "2026-01-01T00:00:00Z", "contract": {"provider": "anthropic", "kind": "flat", "fee": "150.00"}}
        ],
        "attribute_values": [{"id": "av_1", "name": "team", "key": "web", "defaults": {"department": "engineering"}, "recorded_at": "2026-01-01T00:00:00Z", "title": null}],
        "attributes": {"team": "web"},
        "price_table": [
            {"id": "prc_1", "provider": "anthropic", "model": "claude-sonnet-4-5", "kind": "input", "price_per_million": "3", "valid_from": "2026-01-01", "source": "managed", "contract": null, "attribute": null, "recorded_at": "2026-01-01T00:00:00Z"},
            {"id": "prc_2", "provider": "anthropic", "model": "claude-sonnet-4-5", "kind": "output", "price_per_million": "12", "valid_from": "2026-01-01", "source": "organization", "contract": "claude-team", "attribute": "team: web", "recorded_at": "2026-01-01T00:00:00Z"}
        ],
        "submissions": [{"id": "sub-1", "person": "m.ortner@kestrel.example", "from": "2026-10-01", "to": "2026-10-05", "status": "rejected", "reason": "wrong client", "messages": 3, "cost": "1.20"}],
        "asked_to_submit": {"id": "6b657374-0000-4000-8000-000000000009", "requested_by": "n.varga@kestrel.example", "requested_at": "2026-10-20T09:00:00Z", "until": "2026-10-31", "message": null, "done": false},
        "as_of": "2026-10-21T10:00:00Z",
        "something_new": true
    }"#;

    fn service_context() -> Context {
        Context::from_service(SERVICE_JSON).unwrap()
    }

    #[test]
    fn the_service_shape_reads() {
        let context = service_context();
        // The service's price table is in US dollars, whatever currency
        // its reports are shown in.
        assert_eq!(context.currency(), Currency::USD);
        assert_eq!(
            context.person.as_ref().map(|person| person.email.as_str()),
            Some("m.ortner@kestrel.example")
        );
        assert!(context.allows_tag("team"));
        assert!(context.allows_tag("feature"));
        assert!(!context.allows_tag("purpose"));
        assert!(!context.allows_tag("department"));
        assert!(!context.allows_tag("Team"));
        assert_eq!(context.rules.len(), 2);
        assert!(matches!(
            &context.rules[0].then,
            Then::KeyOf { name } if name.as_str() == "feature"
        ));
        assert_eq!(
            context.rules[1].signal,
            Signal::Named("organization.id".into())
        );
        let mine = context.my_rules.first().unwrap();
        assert_eq!(mine.name, "my spikes");
        assert_eq!(mine.scope, Scope::Person(TagValue::new(PERSON).unwrap()));
        assert_eq!(context.tag_values.len(), 2);
        assert_eq!(
            context.tag_values[1].contract.as_ref().unwrap().kind,
            ContractKind::Flat
        );
        assert_eq!(context.attributes.len(), 1);
        assert_eq!(context.attributes[0].person.as_str(), PERSON);
        assert_eq!(
            context
                .asked_to_submit
                .as_ref()
                .unwrap()
                .asked_by
                .as_deref(),
            Some("n.varga@kestrel.example")
        );
        assert_eq!(
            context.asked_to_submit.as_ref().unwrap().cutoff,
            "2026-10-31"
        );
        let prices = context.price_events(Currency::USD).unwrap();
        assert_eq!(prices.len(), 2);
        let Record::PriceRow(row) = &prices[1].record else {
            panic!("a price row")
        };
        assert_eq!(row.contract.as_ref().unwrap().as_str(), "claude-team");
        assert_eq!(row.attribute.as_ref().unwrap().key.as_str(), "web");
        let submissions = context.submission_events().unwrap();
        assert_eq!(submissions.len(), 2);
        let state = State::fold(&submissions, OffsetDateTime::now_utc(), Currency::USD).unwrap();
        let submission = state.submissions().first().unwrap();
        assert_eq!(submission.status.as_str(), "rejected");
        // What tc keeps reads back the same.
        let kept: Context =
            serde_json::from_str(&serde_json::to_string(&context).unwrap()).unwrap();
        assert_eq!(kept, context);
    }

    #[test]
    fn a_service_answer_of_another_shape_is_refused_by_name() {
        // tc 1.0.0 expected `person` to be an object; the service sends the
        // address. Whatever drifts, the error names it.
        let old = SERVICE_JSON.replace(
            r#""person": "m.ortner@kestrel.example""#,
            r#""person": {"email": "m.ortner@kestrel.example"}"#,
        );
        let error = Context::from_service(&old).unwrap_err().to_string();
        assert!(error.contains("organization's context"), "{error}");
        let no_rules = SERVICE_JSON.replace(r#""rules": ["#, r#""rulez": ["#);
        assert!(
            Context::from_service(&no_rules)
                .unwrap_err()
                .to_string()
                .contains("rules")
        );
        let bad_pattern = SERVICE_JSON.replace(r#""pattern": "spike""#, r#""pattern": "(spike""#);
        assert!(
            Context::from_service(&bad_pattern)
                .unwrap_err()
                .to_string()
                .contains("my spikes")
        );
        let bad_attribute = SERVICE_JSON.replace("team: web", "team web");
        assert!(Context::from_service(&bad_attribute).is_ok());
        let context = Context::from_service(&bad_attribute).unwrap();
        assert!(context.price_events(Currency::USD).is_err());
    }

    #[test]
    fn signals_and_rules_go_back_in_the_service_s_words() {
        for word in [
            "branch",
            "working_directory",
            "repository",
            "pull_request_title",
            "subagent_type",
            "prompt_keys",
            "agent_name",
            "config:team",
            "resource:service.name",
            "organization.id",
        ] {
            assert_eq!(signal_text(&signal_of(word)), word);
        }
        assert_eq!(signal_of("keys"), Signal::PromptKeys);
        assert_eq!(signal_of("signal:x"), Signal::Named("x".into()));
        let context = service_context();
        let mine = new_rule(context.my_rules.first().unwrap());
        assert_eq!(
            mine,
            serde_json::json!({"name": "my spikes", "order": 0, "signal": "branch", "pattern": "spike", "tag_name": "purpose", "key": "learning"})
        );
        let finds = new_rule(&context.rules[0]);
        assert_eq!(finds["key"], serde_json::Value::Null);
        assert_eq!(finds["tag_name"], "feature");
    }

    #[test]
    fn without_an_organization_any_tag_name_goes() {
        let context = Context::default();
        assert_eq!(context.currency(), Currency::USD);
        assert!(context.allows_tag("purpose"));
        assert!(!context.allows_tag("not a name"));
        assert!(context.price_events(Currency::USD).unwrap().is_empty());
        assert!(context.submission_events().unwrap().is_empty());
    }

    #[test]
    fn broken_price_rows_are_refused() {
        let context = Context {
            price_table: vec![PriceLine {
                provider: "anthropic".into(),
                model: "x".into(),
                kind: TokenKind::INPUT,
                per_million: "3".into(),
                valid_from: "soon".into(),
                source: None,
                contract: None,
                attribute: None,
            }],
            ..Context::default()
        };
        assert!(context.price_events(Currency::USD).is_err());
    }

    #[test]
    fn an_approved_submission_closes_its_window() {
        let context = Context {
            submissions: vec![
                SubmissionLine {
                    id: "sub-1".into(),
                    from: "2026-10-01".into(),
                    to: "2026-10-05".into(),
                    status: Some("approved".into()),
                    reason: None,
                },
                SubmissionLine {
                    id: "sub-2".into(),
                    from: "2026-10-06".into(),
                    to: "2026-10-06".into(),
                    status: None,
                    reason: None,
                },
            ],
            ..Context::default()
        };
        let events = context.submission_events().unwrap();
        assert_eq!(events.len(), 3);
        let state = State::fold(&events, OffsetDateTime::now_utc(), Currency::USD).unwrap();
        let status: Vec<&str> = state
            .submissions()
            .iter()
            .map(|submission| submission.status.as_str())
            .collect();
        assert_eq!(status, ["approved", "submitted"]);
    }

    #[test]
    fn submissions_with_broken_dates_are_left_out() {
        let context = Context {
            submissions: vec![
                SubmissionLine {
                    id: "sub-1".into(),
                    from: "soon".into(),
                    to: "2026-10-05".into(),
                    status: None,
                    reason: None,
                },
                SubmissionLine {
                    id: "sub-2".into(),
                    from: "2026-10-09".into(),
                    to: "2026-10-05".into(),
                    status: None,
                    reason: None,
                },
            ],
            ..Context::default()
        };
        assert!(context.submission_events().unwrap().is_empty());
    }
}
