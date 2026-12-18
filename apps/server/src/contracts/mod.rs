//! Contracts (docs: Bills, data model "Which contract"): the contracts an
//! organization has, and setting one by hand on the sessions the review
//! list asks about, or the ones a bill's check shows with no contract.
//!
//! A contract comes from a bill, a tag value of `contract` or a rule that
//! creates it; the fold knows them all. Setting one by hand writes one
//! contract assignment per session, which wins over every rule.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::state::State as Fold;
use tokencontroller_core::{
    ContractAssignment, ContractKind, Record, Rule, Scope, SessionId, Signal, SplitTarget, TagName,
    TextPattern, Then,
};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::error::ApiError;
use crate::events::{self, Log, access, json};
use crate::sign_in::Member;
use crate::tags::ContractTermsView;

/// This area's routes, relative to `/api/v1`.
#[must_use]
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_contracts))
        .routes(routes!(assign_contract))
        .routes(routes!(send_sign_in))
        .routes(routes!(take_no_contract))
}

/// One contract as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ContractView {
    /// The contract's key, a value of the tag name `contract`.
    #[schema(example = "anthropic-api")]
    pub key: String,
    /// The title of its tag value, when it has one.
    pub title: Option<String>,
    /// A sign-in's own contract: the rule we ship on how Claude Code was
    /// signed in gave it, and no bill is for it. A message sent with an API
    /// key never falls back onto it. An org manager can send its messages
    /// to another contract.
    pub signed_in: bool,
    #[serde(flatten)]
    pub terms: ContractTermsView,
}

/// `as_of` on the list.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContractsQuery {
    /// The moment to look back to; default now.
    pub as_of: Option<String>,
}

/// The contracts of the fold, by key.
#[must_use]
pub fn views(fold: &Fold) -> Vec<ContractView> {
    fold.contracts()
        .iter()
        .map(|(key, terms)| ContractView {
            key: key.to_string(),
            title: fold
                .values()
                .tag_value(&TagName::contract(), key)
                .and_then(|record| record.title.clone()),
            signed_in: fold.is_signed_in_contract(key),
            terms: ContractTermsView::of(terms),
        })
        .collect()
}

/// Every contract of the organization: from its bills, its tag values of
/// `contract` and the rules that created one.
#[utoipa::path(
    get,
    path = "/contracts",
    tag = "bills",
    params(ContractsQuery),
    responses((status = OK, body = Vec<ContractView>)),
)]
async fn list_contracts(
    State(state): State<AppState>,
    member: Member,
    Query(query): Query<ContractsQuery>,
) -> Result<Json<Vec<ContractView>>, ApiError> {
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(crate::dates::as_of(query.as_of.as_deref())?)?;
    Ok(Json(views(&fold)))
}

/// One contract set by hand on sessions.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct NewContractAssignment {
    /// The contract's key. It must be a contract the organization has.
    #[schema(example = "anthropic-api")]
    pub contract: String,
    /// The sessions it goes on, every message of each. Your own, or with
    /// assign on a filter each session is in.
    pub sessions: Vec<String>,
}

/// What was written.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ContractAssignmentResult {
    pub contract: String,
    /// The sessions that now carry it.
    pub sessions: usize,
}

/// Set a contract by hand on whole sessions: the answer to "which
/// contract?" in the review list. It wins over every rule, and may cover
/// messages before the cutoff, since figures as of the cutoff stay as they
/// were. A later one on the same session supersedes it.
#[utoipa::path(
    post,
    path = "/contract-assignments",
    tag = "splits",
    request_body = NewContractAssignment,
    responses(
        (status = CREATED, body = ContractAssignmentResult),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
        (status = NOT_FOUND, description = "No such session", body = crate::error::ErrorBody),
    ),
)]
async fn assign_contract(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<NewContractAssignment>,
) -> Result<(StatusCode, Json<ContractAssignmentResult>), ApiError> {
    member.require_person()?;
    if request.sessions.is_empty() || request.sessions.len() > 1000 {
        return Err(ApiError::BadRequest("name 1 to 1000 sessions".to_owned()));
    }
    let contract = json::tag_value("contract", request.contract.trim())?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    if !fold.contracts().contains_key(&contract) {
        return Err(ApiError::BadRequest(format!(
            "contract: {contract} is not a contract on record; add it first"
        )));
    }
    let person = member.person()?;
    let mut written = Vec::new();
    for session in &request.sessions {
        let session_id = SessionId::new(session.trim())
            .map_err(|error| ApiError::BadRequest(error.to_string()))?;
        let target = SplitTarget::Session(session_id);
        crate::splits::require_assign(&fold, &person, &target)?;
        let record = Record::ContractAssignment(ContractAssignment {
            target,
            contract: contract.clone(),
        });
        written.push(events::event(record)?.by(person.clone()));
    }
    events::write(&state, &log, &written).await?;
    crate::organizations::record_audit_event(
        &state,
        member.organization_id,
        Some(member.person_id),
        "contract.assigned",
        None,
    );
    Ok((
        StatusCode::CREATED,
        Json(ContractAssignmentResult {
            contract: contract.to_string(),
            sessions: written.len(),
        }),
    ))
}

/// The most sessions one "Put these on" writes, as on the review list.
const MAX_SESSIONS: usize = 1000;

/// Put the messages of a bill's provider in the bill's days that have no
/// contract on the bill's contract: "Put these on anthropic-api" beside the
/// check's line "Same provider, no contract". It writes one contract
/// assignment per session that holds such a message, as the review list
/// does, so it wins over every rule and covers each whole session. Org
/// managers only. Messages that arrive later get their contract as usual.
/// A seat plan's bill leaves out every session with a message sent with an
/// API key, which a seat plan never pays for (ADR 0045).
#[utoipa::path(
    post,
    path = "/bills/{id}/take-no-contract",
    tag = "bills",
    params(("id" = String, Path, description = "The id of the bill event in force")),
    responses(
        (status = CREATED, body = ContractAssignmentResult),
        (status = BAD_REQUEST, description = "More sessions than one call may set", body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
        (status = NOT_FOUND, description = "No bill in force has this id", body = crate::error::ErrorBody),
    ),
)]
async fn take_no_contract(
    State(state): State<AppState>,
    member: Member,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<ContractAssignmentResult>), ApiError> {
    member.require_session()?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let person = member.person()?;
    access::require_org_manager(&fold, &person)?;
    let Some(bill) = fold.bills().find(|bill| bill.id.as_str() == id) else {
        return Err(ApiError::NotFound);
    };
    let contract = fold.contract_of_bill(&bill.value);
    let provider = fold
        .contracts()
        .get(&contract)
        .map_or(bill.value.provider.as_str(), |terms| {
            terms.provider.as_str()
        });
    // A seat plan never pays for usage sent with an API key (ADR 0045): a
    // flat contract takes no session that holds such a message.
    let flat = fold
        .contracts()
        .get(&contract)
        .map(|terms| terms.kind)
        .or(bill.value.contract_kind)
        == Some(ContractKind::Flat);
    let api_key: BTreeSet<&SessionId> = if flat {
        fold.messages()
            .filter(|message| tokencontroller_core::rules::sent_with_api_key(&message.value))
            .map(|message| &message.value.session_id)
            .collect()
    } else {
        BTreeSet::new()
    };
    let sessions: BTreeSet<&SessionId> = fold
        .lines()
        .iter()
        .filter(|line| {
            bill.value.range.contains_moment(line.at)
                && line.contract().is_none()
                && line.model.provider.as_deref() == Some(provider)
                && !api_key.contains(&line.session_id)
        })
        .map(|line| &line.session_id)
        .collect();
    if sessions.len() > MAX_SESSIONS {
        return Err(ApiError::BadRequest(format!(
            "{} sessions have no contract; set them on the review list, or add a rule",
            sessions.len()
        )));
    }
    let mut written = Vec::with_capacity(sessions.len());
    for session_id in sessions {
        let record = Record::ContractAssignment(ContractAssignment {
            target: SplitTarget::Session(session_id.clone()),
            contract: contract.clone(),
        });
        written.push(events::event(record)?.by(person.clone()));
    }
    if !written.is_empty() {
        events::write(&state, &log, &written).await?;
        crate::organizations::record_audit_event(
            &state,
            member.organization_id,
            Some(member.person_id),
            "contract.assigned",
            None,
        );
    }
    Ok((
        StatusCode::CREATED,
        Json(ContractAssignmentResult {
            contract: contract.to_string(),
            sessions: written.len(),
        }),
    ))
}

/// Where a sign-in's messages go instead.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SendSignIn {
    /// The contract the sign-in's messages belong to, such as the
    /// `claude-team` seat plan typed in under Bills. It must be a contract
    /// of the same provider.
    #[schema(example = "claude-team")]
    pub to: String,
}

/// Send the messages of a sign-in's own contract, such as
/// `anthropic-85249816`, to another contract of the same provider: "this
/// sign-in is our Claude Team plan". It adds an organization rule on
/// `organization.id`, which wins over the rule we ship, runs back over every
/// message, also before the cutoff, and can be removed under Rules. The
/// sign-in's contract then has no message and goes. Org managers only.
#[utoipa::path(
    post,
    path = "/contracts/{key}/send",
    tag = "bills",
    params(("key" = String, Path, description = "The sign-in's contract, such as `anthropic-85249816`")),
    request_body = SendSignIn,
    responses(
        (status = CREATED, body = crate::organizations::RuleView),
        (status = BAD_REQUEST, description = "Not a sign-in's contract, or no such contract to send to", body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
async fn send_sign_in(
    State(state): State<AppState>,
    member: Member,
    Path(key): Path<String>,
    Json(request): Json<SendSignIn>,
) -> Result<(StatusCode, Json<crate::organizations::RuleView>), ApiError> {
    member.require_session()?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let person = member.person()?;
    access::require_org_manager(&fold, &person)?;
    let from = json::tag_value("contract", key.trim())?;
    let to = json::tag_value("contract", request.to.trim())?;
    let short = from
        .as_str()
        .strip_prefix("anthropic-")
        .filter(|_| fold.is_signed_in_contract(&from))
        .ok_or_else(|| {
            ApiError::BadRequest(format!(
                "{from} is not a sign-in's own contract; set a contract on its sessions instead"
            ))
        })?;
    let provider = fold
        .contracts()
        .get(&from)
        .map(|terms| terms.provider.clone());
    match fold.contracts().get(&to) {
        Some(terms) if Some(&terms.provider) == provider.as_ref() && to != from => {}
        _ => {
            return Err(ApiError::BadRequest(format!(
                "contract: {to} is not another contract of the same provider; add it first"
            )));
        }
    }
    let pattern = TextPattern::new(&format!("(?i)^{short}"))
        .map_err(|error| ApiError::Internal(error.into()))?;
    let order = fold
        .rules()
        .filter(|rule| rule.value.scope == Scope::Organization)
        .map(|rule| rule.value.order.saturating_add(10))
        .max()
        .unwrap_or(10);
    let rule = Rule {
        name: format!("Claude sign-in {short} is {to}"),
        scope: Scope::Organization,
        order,
        signal: Signal::Named(tokencontroller_core::rules::SIGNED_IN_ORGANIZATION.to_owned()),
        pattern,
        then: Then::Tag {
            name: TagName::contract(),
            key: to,
        },
        contract: None,
    };
    let event = events::event(Record::Rule(rule.clone()))?.by(person);
    events::write(&state, &log, std::slice::from_ref(&event)).await?;
    crate::organizations::record_audit_event(
        &state,
        member.organization_id,
        Some(member.person_id),
        "rule.added",
        None,
    );
    Ok((
        StatusCode::CREATED,
        Json(crate::organizations::RuleView::of(&event, &rule)),
    ))
}
