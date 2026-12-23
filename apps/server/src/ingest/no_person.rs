//! Telemetry on _no person_, and the ids telemetry named people by (docs:
//! Account > People, Collect > Telemetry push). A message whose agent named
//! no member waits on [`NO_PERSON`] with the ids it carried; once a member
//! has one of those ids, as their email or an other id, [`claim`] moves it
//! to them with a new message event that supersedes the old one (ADR 0036).
//! The log keeps both, and who moved it.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::{Capability, Event, Filter, Money, Record, TagValue};
use utoipa::ToSchema;
use uuid::Uuid;

use super::model::PersonId;
use super::otlp::PERSON_ATTRIBUTES;
use super::store::{self, BY_TOKEN, CLAIM_REFUSED, NO_PERSON, PERSON_BY};
use crate::AppState;
use crate::error::ApiError;
use crate::events::{self, Log, access, json};
use crate::sign_in::Member;

/// The signal agents name their machine by (OpenTelemetry's `host.name`).
const HOST: &str = "host.name";

/// One id that came with telemetry on _no person_.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct UnmatchedId {
    /// Where the agent sent it, such as `user.email` or `user.name`.
    pub attribute: String,
    /// The id as the agent sent it.
    pub id: String,
    /// Messages on _no person_ that carry it.
    pub messages: u64,
    /// Their cost, in `currency`; messages not priced yet add nothing.
    pub cost: String,
    /// Those of them with no cost figure: not priced yet, or a count
    /// error. When it is all of them, `cost` is no figure either.
    pub not_priced: u64,
    /// The machines they came from, where the agent named one.
    pub hosts: Vec<String>,
    /// The other ids those messages carried, as `attribute=id`, looked up
    /// after this one. Each message shows under its first id only, so the
    /// rows add up to `no_person_messages`; any of its ids still claims it.
    pub also: Vec<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub last_at: OffsetDateTime,
    /// The member these messages named who holds an organization token of
    /// their own, so the shared token could not name them: sent by someone
    /// without their token file, maybe not them. Empty when the ids name no
    /// such member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claims_token_holder: Option<String>,
    /// The claim came with a gateway token, as an id the gateway's sign-in
    /// does not stamp, such as `enduser.id`: relayed by the gateway, not
    /// checked by it. False for a claim through the shared token.
    pub claim_through_gateway: bool,
}

/// One id by which telemetry named a member. The agent sent it, nobody
/// checked it: anyone with the organization token can send any id. Unless
/// it came with a gateway token, whose gateway signed the person in.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ClaimedId {
    /// The member's email.
    pub person: String,
    pub attribute: String,
    pub id: String,
    /// Sent with a gateway token as an id the gateway's sign-in stamps
    /// (`user.email`, `user.id`): the gateway checked it, so it is not a
    /// bare claim. Such ids are listed apart from the same id sent with the
    /// shared token.
    pub through_gateway: bool,
    pub messages: u64,
    /// The machines they came from, where the agent named one. More than
    /// one may be fine (a laptop and a desktop), or someone else's machine
    /// using the id.
    pub hosts: Vec<String>,
}

/// An id that named another member than the one an organization token for
/// one person was made for. The token decides: the messages stay on its
/// person. The id is worth a look: a shared token, a copied settings file,
/// or a colleague's address typed by mistake.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TokenMismatch {
    /// The email of the member the token was made for, who has the
    /// messages.
    pub person: String,
    /// Where the agent sent the id, such as `user.email`.
    pub attribute: String,
    pub id: String,
    /// The email of the member the id names.
    pub names: String,
    pub messages: u64,
    /// The machines they came from, where the agent named one.
    pub hosts: Vec<String>,
}

/// Spend on _no person_ whose agent sent no id at all, such as Codex or
/// Gemini CLI on an API key, or Copilot CLI without identity capture: one
/// group per agent and machine. No id can claim it; a token for one person
/// or an email set for the agent names the person from then on.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NoIdSpend {
    /// The agent harness, such as `codex-cli`.
    pub agent: String,
    /// The machine, where the agent named one.
    pub host: Option<String>,
    pub messages: u64,
    /// Sessions those messages belong to.
    pub sessions: u64,
    /// Their cost, in `currency`; messages not priced yet add nothing.
    pub cost: String,
    /// Those of them with no cost figure: not priced yet, or a count
    /// error.
    pub not_priced: u64,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub last_at: OffsetDateTime,
}

/// Telemetry's people: the ids that came with spend on _no person_, the
/// spend that came with none, and the unchecked ids that named members.
#[derive(Debug, Serialize, ToSchema)]
pub struct TelemetryPeople {
    /// The currency of every cost: the organization's reporting currency,
    /// each message at the rate of its month's last day as that month's
    /// report shows it, or US dollars while one of those rates is not
    /// known.
    pub currency: String,
    /// Messages on _no person_.
    pub no_person_messages: u64,
    /// Their cost.
    pub no_person_cost: String,
    /// Those of them with no cost figure: not priced yet, or a count
    /// error. They add nothing to `no_person_cost`.
    pub no_person_not_priced: u64,
    /// Those of them whose agent named a member with a token of their own,
    /// a claim the token they came with could not make. The rest named no
    /// member at all.
    pub no_person_claims_refused: u64,
    /// The first id each of those messages carries, in lookup order, most
    /// messages first. A message counts once, under its first id; its
    /// other ids are in `also`.
    pub no_person: Vec<UnmatchedId>,
    /// Messages on _no person_ that carry no id, by agent and machine, most
    /// messages first.
    pub no_id: Vec<NoIdSpend>,
    /// Ids that named a member, by member. Messages sent with an
    /// organization token for one person are not here: the token, not the
    /// agent, named them.
    pub claimed: Vec<ClaimedId>,
    /// Messages sent with an organization token for one person whose agent
    /// named another member, by person, attribute and id. They stay on the
    /// token's person.
    pub token_mismatches: Vec<TokenMismatch>,
}

/// The ids a message's agent sent, in the order they are looked up.
fn ids_of(resource: &BTreeMap<String, String>) -> Vec<PersonId> {
    PERSON_ATTRIBUTES
        .iter()
        .filter_map(|attribute| {
            resource
                .get(*attribute)
                .map(|value| PersonId::new(attribute, value))
        })
        .collect()
}

/// Telemetry on _no person_ with the ids it carries, and the ids that
/// named members without a token for one person. Org managers only.
#[utoipa::path(
    get,
    path = "/telemetry-people",
    tag = "members",
    responses(
        (status = OK, body = TelemetryPeople),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
pub(super) async fn telemetry_people(
    State(state): State<AppState>,
    member: Member,
) -> Result<Json<TelemetryPeople>, ApiError> {
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    access::require_org_manager(&fold, &member.person()?)?;
    let currency = fold.currency();
    let costs = costs_of(&fold);
    let money_error = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let shown = Shown::of(&state, member.organization_id, &fold).await?;

    let mut total_messages: u64 = 0;
    let mut total_not_priced: u64 = 0;
    let mut total_cost = Money::zero(shown.0.to);
    let mut unmatched = Unmatched::new();
    let mut claimed = Claims::new();
    let mut no_id = NoIdGroups::default();
    let matched = fold.matched();
    let caller = member.person()?;
    // The same rule that moves messages and that an import's preview counts
    // by says which stay because they name a member with a token of their
    // own, so People, the Overview and the preview agree.
    let rules = ClaimRules::load(&state, member.organization_id, &fold, &caller).await?;
    let refused = rules.refused(&fold);
    let people = &rules.people;
    let mut mismatches = Mismatches::new();
    let claims_refused = refused
        .keys()
        .filter(|key| !matched.contains_key(*key))
        .count();
    let gateway_records = &rules.gateway_records;
    for recorded in fold.messages() {
        let message = &recorded.value;
        // A message matched to another source's counts there, as in reports.
        if matched.contains_key(&message.key()) {
            continue;
        }
        let resource = &message.signals.resource;
        let host = resource.get(HOST);
        let gateway = message
            .received
            .as_ref()
            .is_some_and(|id| gateway_records.contains(id));
        if message.person.as_str() == NO_PERSON {
            let priced = costs.get(&message.key()).copied().flatten();
            let cost = Priced {
                money: shown
                    .convert(message.at, priced.unwrap_or_else(|| Money::zero(currency)))
                    .map_err(money_error)?,
                not_priced: u64::from(priced.is_none()),
            };
            total_messages = total_messages.saturating_add(1);
            total_not_priced = total_not_priced.saturating_add(cost.not_priced);
            total_cost = total_cost.checked_add(cost.money).map_err(money_error)?;
            let ids = ids_of(resource);
            if ids.is_empty() {
                no_id.add(message, host, cost).map_err(money_error)?;
            }
            let holder = refused.get(&message.key());
            add_unmatched(
                &mut unmatched,
                &ids,
                (message, gateway, holder.map(String::as_str)),
                host,
                cost,
            )
            .map_err(money_error)?;
        } else if let Some(attribute) = resource.get(PERSON_BY)
            && attribute != BY_TOKEN
            && let Some(id) = resource.get(attribute)
        {
            add_claim(&mut claimed, message, (attribute, id), gateway, host);
        } else if resource.get(PERSON_BY).is_some_and(|by| by == BY_TOKEN)
            && let Some(other) = other_member(people, message, resource)
        {
            add_mismatch(&mut mismatches, message, other, host);
        }
    }
    let out = |money: Money| -> Result<String, ApiError> { Ok(json::money(money)) };
    let no_person = ids_on_no_person(unmatched, &out)?;
    let mut claimed: Vec<ClaimedId> = claimed.into_values().collect();
    for id in &mut claimed {
        id.hosts.sort();
    }
    let mut token_mismatches: Vec<TokenMismatch> = mismatches.into_values().collect();
    for mismatch in &mut token_mismatches {
        mismatch.hosts.sort();
    }
    Ok(Json(TelemetryPeople {
        currency: shown.0.to.code(),
        no_person_messages: total_messages,
        no_person_cost: out(total_cost)?,
        no_person_not_priced: total_not_priced,
        no_person_claims_refused: u64::try_from(claims_refused).unwrap_or(u64::MAX),
        no_person,
        no_id: no_id.finish(&out)?,
        claimed,
        token_mismatches,
    }))
}

/// Each message's cost figure. A message with none (not priced yet, a count
/// error) adds nothing and is counted as not priced, never shown as zero.
fn costs_of(
    fold: &tokencontroller_core::state::State,
) -> BTreeMap<tokencontroller_core::MessageKey, Option<Money>> {
    fold.message_costs()
        .iter()
        .map(|line| {
            (
                (line.session_id.clone(), line.message_id.clone()),
                line.cost.amount,
            )
        })
        .collect()
}

/// Ids that named members by person, attribute, lowercased id and whether a
/// gateway token's gateway id named them.
type Claims = BTreeMap<(String, String, String, bool), ClaimedId>;

/// Counts a message under the id that named its member. `gateway`: it came
/// with a gateway token, by its received record.
fn add_claim(
    claimed: &mut Claims,
    message: &tokencontroller_core::Message,
    (attribute, id): (&str, &str),
    gateway: bool,
    host: Option<&String>,
) {
    let through_gateway = store::may_name_token_holder(gateway, attribute);
    let entry = claimed
        .entry((
            message.person.to_string(),
            attribute.to_owned(),
            id.to_lowercase(),
            through_gateway,
        ))
        .or_insert_with(|| ClaimedId {
            person: message.person.to_string(),
            attribute: attribute.to_owned(),
            id: id.to_owned(),
            through_gateway,
            messages: 0,
            hosts: Vec::new(),
        });
    entry.messages = entry.messages.saturating_add(1);
    add_host(&mut entry.hosts, host);
}

/// Mismatches by the token's person, attribute and lowercased id.
type Mismatches = BTreeMap<(String, String, String), TokenMismatch>;

/// Counts a message sent with a token for one person under the id that
/// named another member.
fn add_mismatch(
    mismatches: &mut Mismatches,
    message: &tokencontroller_core::Message,
    (names, attribute, id): (&str, &str, &str),
    host: Option<&String>,
) {
    let entry = mismatches
        .entry((
            message.person.to_string(),
            attribute.to_owned(),
            id.to_lowercase(),
        ))
        .or_insert_with(|| TokenMismatch {
            person: message.person.to_string(),
            attribute: attribute.to_owned(),
            id: id.to_owned(),
            names: names.to_owned(),
            messages: 0,
            hosts: Vec::new(),
        });
    entry.messages = entry.messages.saturating_add(1);
    add_host(&mut entry.hosts, host);
}

/// The first id a message's agent sent that names another member than the
/// message's person: that member's email, the attribute and the id.
fn other_member<'p, 'r>(
    people: &'p BTreeMap<String, String>,
    message: &tokencontroller_core::Message,
    resource: &'r BTreeMap<String, String>,
) -> Option<(&'p str, &'r str, &'r str)> {
    PERSON_ATTRIBUTES.iter().find_map(|attribute| {
        let (name, id) = resource.get_key_value(*attribute)?;
        let email = people.get(&id.to_lowercase())?;
        (!email.eq_ignore_ascii_case(message.person.as_str())).then_some((
            email.as_str(),
            name.as_str(),
            id.as_str(),
        ))
    })
}

/// One message's cost as shown, and 1 when it has no figure.
#[derive(Clone, Copy)]
struct Priced {
    money: Money,
    not_priced: u64,
}

/// The ids on _no person_ so far, by attribute and id, with their cost.
type Unmatched = BTreeMap<(String, String), (UnmatchedId, Money)>;

/// Counts a message on _no person_ under the first of its `ids`, and its
/// other ids beside it. `holder`: the member with a token of their own
/// whom its ids name, so it stays ([`Fate::Refused`]).
fn add_unmatched(
    unmatched: &mut Unmatched,
    ids: &[PersonId],
    (message, gateway, holder): (&tokencontroller_core::Message, bool, Option<&str>),
    host: Option<&String>,
    cost: Priced,
) -> Result<(), tokencontroller_core::MoneyError> {
    let Some((first, others)) = ids.split_first() else {
        return Ok(());
    };
    let (entry, entry_cost) = unmatched
        .entry((first.attribute.clone(), first.value.clone()))
        .or_insert_with(|| {
            (
                UnmatchedId {
                    attribute: first.attribute.clone(),
                    id: first.value.clone(),
                    messages: 0,
                    cost: String::new(),
                    not_priced: 0,
                    hosts: Vec::new(),
                    also: Vec::new(),
                    last_at: message.at,
                    claims_token_holder: None,
                    claim_through_gateway: false,
                },
                Money::zero(cost.money.currency()),
            )
        });
    entry.messages = entry.messages.saturating_add(1);
    entry.not_priced = entry.not_priced.saturating_add(cost.not_priced);
    *entry_cost = entry_cost.checked_add(cost.money)?;
    entry.last_at = entry.last_at.max(message.at);
    add_host(&mut entry.hosts, host);
    // The member with a token of their own whom the message names, by the
    // rule that keeps it here.
    if let Some(holder) = holder {
        entry
            .claims_token_holder
            .get_or_insert_with(|| holder.to_owned());
        entry.claim_through_gateway |= gateway;
    }
    for other in others {
        let also = format!("{}={}", other.attribute, other.value);
        if !entry.also.contains(&also) {
            entry.also.push(also);
        }
    }
    Ok(())
}

/// The ids on _no person_ with their costs written by `out`, most messages
/// first.
fn ids_on_no_person(
    unmatched: Unmatched,
    out: &dyn Fn(Money) -> Result<String, ApiError>,
) -> Result<Vec<UnmatchedId>, ApiError> {
    let mut ids = Vec::with_capacity(unmatched.len());
    for (mut id, cost) in unmatched.into_values() {
        id.cost = out(cost)?;
        id.hosts.sort();
        ids.push(id);
    }
    ids.sort_by(|a, b| b.messages.cmp(&a.messages).then_with(|| a.id.cmp(&b.id)));
    Ok(ids)
}

/// The rates costs are shown at: each message in the reporting currency at
/// the rate of the last day of its month, as a report of that month shows
/// it, or all in the fold's own currency while one of those rates is
/// missing, which the answer's `currency` then says.
struct Shown(crate::bills::rates::MonthEndRates);

impl Shown {
    async fn of(
        state: &AppState,
        organization_id: uuid::Uuid,
        fold: &tokencontroller_core::state::State,
    ) -> Result<Self, ApiError> {
        let reporting =
            crate::organizations::reporting_currency(&state.db, organization_id).await?;
        let months = fold
            .messages()
            .filter(|recorded| recorded.value.person.as_str() == NO_PERSON)
            .map(|recorded| crate::bills::rates::month_end(recorded.value.at));
        Ok(Self(
            crate::bills::rates::MonthEndRates::of(&state.db, fold.currency(), reporting, months)
                .await?,
        ))
    }

    /// A message's cost at the rate of its month's last day.
    fn convert(
        &self,
        at: OffsetDateTime,
        money: Money,
    ) -> Result<Money, tokencontroller_core::MoneyError> {
        self.0.convert(crate::bills::rates::month_end(at), money)
    }
}

/// Spend with no id, grouped by agent and machine, with its cost and the
/// sessions it came from.
#[derive(Default)]
struct NoIdGroups(BTreeMap<NoIdKey, NoIdGroup>);

/// An agent and the machine it named, if any.
type NoIdKey = (String, Option<String>);

/// A group so far: its figures, its cost and its sessions.
type NoIdGroup = (NoIdSpend, Option<Money>, BTreeSet<String>);

impl NoIdGroups {
    fn add(
        &mut self,
        message: &tokencontroller_core::Message,
        host: Option<&String>,
        cost: Priced,
    ) -> Result<(), tokencontroller_core::MoneyError> {
        let (entry, entry_cost, sessions) = self
            .0
            .entry((message.agent_harness.clone(), host.cloned()))
            .or_insert_with(|| {
                (
                    NoIdSpend {
                        agent: message.agent_harness.clone(),
                        host: host.cloned(),
                        messages: 0,
                        sessions: 0,
                        cost: String::new(),
                        not_priced: 0,
                        last_at: message.at,
                    },
                    None,
                    BTreeSet::new(),
                )
            });
        entry.messages = entry.messages.saturating_add(1);
        entry.not_priced = entry.not_priced.saturating_add(cost.not_priced);
        *entry_cost = Some(match entry_cost {
            Some(sum) => sum.checked_add(cost.money)?,
            None => cost.money,
        });
        entry.last_at = entry.last_at.max(message.at);
        sessions.insert(message.session_id.to_string());
        Ok(())
    }

    /// The groups, most messages first, with each cost written by `out`.
    fn finish(
        self,
        out: &dyn Fn(Money) -> Result<String, ApiError>,
    ) -> Result<Vec<NoIdSpend>, ApiError> {
        let mut groups = Vec::with_capacity(self.0.len());
        for (mut spend, cost, sessions) in self.0.into_values() {
            spend.cost = cost.map(out).transpose()?.unwrap_or_default();
            spend.sessions = u64::try_from(sessions.len()).unwrap_or(u64::MAX);
            groups.push(spend);
        }
        groups.sort_by(|a, b| {
            b.messages
                .cmp(&a.messages)
                .then_with(|| a.agent.cmp(&b.agent))
        });
        Ok(groups)
    }
}

/// Adds a machine to a list once.
fn add_host(hosts: &mut Vec<String>, host: Option<&String>) {
    if let Some(host) = host
        && !hosts.contains(host)
    {
        hosts.push(host.clone());
    }
}

/// What becomes of a message on _no person_ whose ids name a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// It moves to the member.
    Moves,
    /// It stays: it came through the shared token and names a member with
    /// a token of their own (ADR 0046, ADR 0048).
    Refused,
    /// It stays: it is dated before the cutoff and whoever moves it holds
    /// no adjust.
    BeforeCutoff,
}

/// A message on _no person_ whose ids name a member, and its fate.
pub struct Named<'f> {
    pub recorded: &'f tokencontroller_core::state::Recorded<tokencontroller_core::Message>,
    /// The member's email, as `people` holds it.
    pub email: String,
    /// The attribute whose id named them.
    pub attribute: String,
    pub fate: Fate,
}

/// What decides whether a message on _no person_ moves: whose each id
/// is, who holds a token of their own, which received records came with
/// a gateway token, and whether whoever moves it may adjust before the
/// cutoff. [`claim`] moves by these; an import's preview adds the file's
/// people to `people` and counts by the same rule.
pub struct ClaimRules {
    /// Every member's email and other ids, lowercased, with the email of
    /// the member each names (`other_ids::people_by_id`).
    pub people: BTreeMap<String, String>,
    /// Lowercased emails of members with a token of their own.
    pub owners: BTreeSet<String>,
    /// The received records that came with a gateway token.
    pub gateway_records: BTreeSet<String>,
    may_adjust: bool,
}

impl ClaimRules {
    /// The organization's rules as they stand, for messages moved by `by`.
    ///
    /// # Errors
    ///
    /// A database error.
    pub async fn load(
        state: &AppState,
        organization_id: Uuid,
        fold: &tokencontroller_core::state::State,
        by: &TagValue,
    ) -> Result<Self, ApiError> {
        Ok(Self {
            people: crate::organizations::other_ids::people_by_id(&state.db, organization_id)
                .await?,
            owners: crate::organizations::other_ids::with_own_token(&state.db, organization_id)
                .await?,
            gateway_records: super::received::through_gateway(&state.db, organization_id).await?,
            may_adjust: access::require(fold, by, Capability::Adjust, &Filter::default()).is_ok(),
        })
    }

    /// The messages on _no person_ that stay because they name a member
    /// with a token of their own ([`Fate::Refused`]), with that member's
    /// email.
    #[must_use]
    pub fn refused(
        &self,
        fold: &tokencontroller_core::state::State,
    ) -> BTreeMap<tokencontroller_core::MessageKey, String> {
        self.named(fold)
            .into_iter()
            .filter(|named| named.fate == Fate::Refused)
            .map(|named| (named.recorded.value.key(), named.email))
            .collect()
    }

    /// Every message on _no person_ whose ids name a member under these
    /// rules, with what becomes of it.
    #[must_use]
    pub fn named<'f>(&self, fold: &'f tokencontroller_core::state::State) -> Vec<Named<'f>> {
        let cutoff = fold.cutoff();
        let mut named = Vec::new();
        for recorded in fold.messages() {
            let message = &recorded.value;
            if message.person.as_str() != NO_PERSON {
                continue;
            }
            let ids = ids_of(&message.signals.resource);
            let Some((email, attribute)) = store::person_and_attribute(&self.people, &ids) else {
                continue;
            };
            // A member with a token of their own is named by it alone
            // (ADR 0046), or by the gateway ids sent with a gateway token
            // (ADR 0048).
            let fate = if self.owners.contains(&email.to_lowercase())
                && !store::may_name_token_holder(
                    message
                        .received
                        .as_ref()
                        .is_some_and(|id| self.gateway_records.contains(id)),
                    attribute,
                ) {
                Fate::Refused
            } else if !self.may_adjust
                && cutoff
                    .is_some_and(|cutoff| tokencontroller_core::price::date_of(message.at) < cutoff)
            {
                Fate::BeforeCutoff
            } else {
                Fate::Moves
            };
            named.push(Named {
                recorded,
                email: email.to_owned(),
                attribute: attribute.to_owned(),
                fate,
            });
        }
        named
    }
}

/// What [`claim`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Claimed {
    /// Messages moved from _no person_ to a member.
    pub moved: usize,
    /// Messages a member's id names that stay on _no person_ because they
    /// are dated before the cutoff and `by` holds no adjust.
    pub before_cutoff: usize,
}

/// Moves every message on _no person_ whose ids now name a member to that
/// member: each gets a new message event, recorded by `by`, that
/// supersedes the old one and says by which attribute the member was
/// found. Called whenever members or their other ids change. Messages
/// dated before the cutoff move only when `by` holds adjust, and a claim
/// through the shared token never moves onto a member with a token of
/// their own ([`ClaimRules`]); only an org manager's explicit choice moves
/// those ([`this_is`]).
///
/// # Errors
///
/// A database error, or a log that cannot be folded.
pub async fn claim(
    state: &AppState,
    organization_id: Uuid,
    by: &TagValue,
) -> Result<Claimed, ApiError> {
    let log = Log::load(state, organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let rules = ClaimRules::load(state, organization_id, &fold, by).await?;
    let mut done = Claimed::default();
    let mut moves = Moves::default();
    for named in rules.named(&fold) {
        match named.fate {
            Fate::Refused => continue,
            Fate::BeforeCutoff => {
                done.before_cutoff = done.before_cutoff.saturating_add(1);
                continue;
            }
            Fate::Moves => {}
        }
        moves.add(named.recorded, &named.email, &named.attribute, by)?;
    }
    done.moved = moves.write(state, organization_id, &log).await?;
    Ok(done)
}

/// New message events that move messages off _no person_, each message
/// once, with the rows that remember which event holds it.
#[derive(Default)]
struct Moves {
    events: Vec<Event>,
    rows: Vec<(String, String, tokencontroller_core::EventId)>,
    seen: BTreeSet<tokencontroller_core::MessageKey>,
}

impl Moves {
    /// Moves a message to the member with `email`, found by `attribute`,
    /// by a new event recorded by `by` that supersedes the old one.
    fn add(
        &mut self,
        recorded: &tokencontroller_core::state::Recorded<tokencontroller_core::Message>,
        email: &str,
        attribute: &str,
        by: &TagValue,
    ) -> Result<(), ApiError> {
        let message = &recorded.value;
        if !self.seen.insert(message.key()) {
            return Ok(());
        }
        let mut moved = message.clone();
        moved.person = events::person(email)?;
        moved
            .signals
            .resource
            .insert(PERSON_BY.to_owned(), attribute.to_owned());
        // Named now: a refusal from when the member held a token is no
        // longer true of the moved message.
        moved.signals.resource.remove(CLAIM_REFUSED);
        let event = events::event(Record::Message(Box::new(moved)))?
            .superseding(recorded.id.clone())
            .by(by.clone());
        self.rows.push((
            message.session_id.to_string(),
            message.message_id.to_string(),
            event.id.clone(),
        ));
        self.events.push(event);
        Ok(())
    }

    /// Appends the moves in one transaction; returns how many messages
    /// moved.
    async fn write(
        self,
        state: &AppState,
        organization_id: Uuid,
        log: &Log,
    ) -> Result<usize, ApiError> {
        if self.events.is_empty() {
            return Ok(0);
        }
        log.check_with(&self.events)?;
        let mut tx = state.db.begin().await?;
        for event in &self.events {
            events::append(&mut tx, organization_id, event).await?;
        }
        store::remember_message_events(&mut tx, organization_id, &self.rows).await?;
        tx.commit().await?;
        let moved = self.events.len();
        tracing::info!(%organization_id, moved, "messages moved from no person");
        Ok(moved)
    }
}

/// An org manager's answer to "Whose is it?" for an id on _no person_.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ThisIs {
    /// Where the agent sent the id, such as `user.email`.
    #[schema(example = "user.email")]
    pub attribute: String,
    /// The id as the agent sent it; case does not matter.
    #[schema(example = "pat.k@gmail.example")]
    pub id: String,
    /// The member it belongs to.
    pub person_id: Uuid,
}

/// What [`this_is`] did.
#[derive(Debug, Serialize, ToSchema)]
pub struct ThisIsDone {
    /// The member's email.
    pub person: String,
    /// Messages moved from _no person_ to them.
    pub moved: usize,
    /// Messages with the id that stay on _no person_ because they are
    /// dated before the cutoff and the caller holds no adjust.
    pub before_cutoff: usize,
    /// Whether the id is now among the member's other ids, so telemetry
    /// that names it from now on is theirs by the usual rule. False when
    /// it names another member already, or the member has the most other
    /// ids.
    pub id_saved: bool,
}

/// Says whose an id on _no person_ is. Every message on _no person_ that
/// carries the id under its attribute moves to the member, also when the
/// member holds a token of their own: an org manager's explicit choice,
/// which no shared token can make (ADR 0046). Messages dated before the
/// cutoff move only for a caller who holds adjust. The id is saved among
/// the member's other ids when no member has it; telemetry that sends it
/// later follows the usual rule. Org managers only.
#[utoipa::path(
    post,
    path = "/telemetry-people/this-is",
    tag = "members",
    request_body = ThisIs,
    responses(
        (status = OK, body = ThisIsDone),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
        (status = NOT_FOUND, body = crate::error::ErrorBody),
    ),
)]
pub(super) async fn this_is(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<ThisIs>,
) -> Result<Json<ThisIsDone>, ApiError> {
    member.require_session()?;
    let organization_id = member.organization_id;
    let log = Log::load(&state, organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let caller = member.person()?;
    access::require_org_manager(&fold, &caller)?;
    if !PERSON_ATTRIBUTES.contains(&request.attribute.as_str()) {
        return Err(ApiError::BadRequest(format!(
            "{:?} is not an attribute telemetry names people by: one of {}",
            request.attribute,
            PERSON_ATTRIBUTES.join(", ")
        )));
    }
    let id = request.id.trim().to_lowercase();
    let target = sqlx::query_as!(
        Target,
        r#"SELECT email, ARRAY(SELECT other_id FROM person_other_ids o
                               WHERE o.organization_id = p.organization_id AND o.person_id = p.id
                               ORDER BY other_id) AS "other_ids!"
           FROM people p WHERE p.organization_id = $1 AND p.id = $2 AND p.removed_at IS NULL"#,
        organization_id,
        request.person_id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let id_saved = save_id(&state, organization_id, request.person_id, &target, &id).await?;
    let may_adjust =
        access::require(&fold, &caller, Capability::Adjust, &Filter::default()).is_ok();
    let cutoff = fold.cutoff();
    let mut pending = Moves::default();
    let mut before_cutoff: usize = 0;
    for recorded in fold.messages() {
        let message = &recorded.value;
        let carries = message
            .signals
            .resource
            .get(&request.attribute)
            .is_some_and(|value| value.trim().eq_ignore_ascii_case(&id));
        if message.person.as_str() != NO_PERSON || !carries {
            continue;
        }
        if !may_adjust
            && cutoff
                .is_some_and(|cutoff| tokencontroller_core::price::date_of(message.at) < cutoff)
        {
            before_cutoff = before_cutoff.saturating_add(1);
            continue;
        }
        pending.add(recorded, &target.email, &request.attribute, &caller)?;
    }
    let moved = pending.write(&state, organization_id, &log).await?;
    crate::organizations::record_audit_event(
        &state,
        organization_id,
        Some(member.person_id),
        "member.changed",
        Some(request.person_id),
    );
    Ok(Json(ThisIsDone {
        person: target.email,
        moved,
        before_cutoff,
        id_saved,
    }))
}

/// The member [`this_is`] names, with their other ids.
struct Target {
    email: String,
    other_ids: Vec<String>,
}

/// Saves `id` among the member's other ids when no member has it and it
/// can be one (no spaces, not too long, room for one more); the messages
/// move either way. Whether the member has the id now.
async fn save_id(
    state: &AppState,
    organization_id: Uuid,
    person_id: Uuid,
    target: &Target,
    id: &str,
) -> Result<bool, ApiError> {
    let people = crate::organizations::other_ids::people_by_id(&state.db, organization_id).await?;
    if let Some(email) = people.get(id) {
        return Ok(email.eq_ignore_ascii_case(&target.email));
    }
    let mut ids = target.other_ids.clone();
    ids.push(id.to_owned());
    let Ok(ids) = crate::organizations::other_ids::clean(&ids, &target.email) else {
        return Ok(false);
    };
    let mut tx = state.db.begin().await?;
    crate::organizations::other_ids::set(&mut tx, organization_id, person_id, &ids).await?;
    tx.commit().await?;
    Ok(true)
}
