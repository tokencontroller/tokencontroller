//! `GET /me/context`: what the CLI needs to split sessions like the
//! service does, so a split shown on the machine is the split the fold
//! gives; and `POST /me/rule-match`: the feature a rule gives one of your
//! own sessions, which the context cannot hold (ADR 0049).

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::rules::{self, RuleView};
use crate::AppState;
use crate::error::ApiError;
use crate::events::Log;
use crate::events::json::TagsSchema;
use crate::price_table::PriceRowView;
use crate::sign_in::Member;
use crate::submissions::{SubmissionView, SubmitRequestView};
use crate::tags::{self, AttributeValueView, TagValueView};

/// A tag or attribute name on the organization's list.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NameView {
    pub name: String,
    /// `tag` or `attribute`.
    pub kind: tags::Kind,
    pub built_in: bool,
}

/// What a local tool needs to split sessions like the service does.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Context {
    pub organization: super::OrganizationSummary,
    /// You, as the tag value `person`.
    pub person: String,
    pub reporting_currency: String,
    /// The cutoff, `YYYY-MM-DD`, if one was set.
    pub cutoff: Option<String>,
    /// The organization's rules and your own, in the order they run.
    pub rules: Vec<RuleView>,
    pub names: Vec<NameView>,
    /// The tag values you may view, and the contracts your rules set with
    /// their provider and kind only, so a local tool prices them as the
    /// service does.
    pub tag_values: Vec<TagValueView>,
    pub attribute_values: Vec<AttributeValueView>,
    /// Your attributes today.
    #[schema(value_type = TagsSchema)]
    pub attributes: BTreeMap<String, String>,
    /// The price table rows in force.
    pub price_table: Vec<PriceRowView>,
    /// Your own submissions, the latest window first.
    pub submissions: Vec<SubmissionView>,
    /// The earliest open request to submit that you have not met yet.
    pub asked_to_submit: Option<SubmitRequestView>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub as_of: OffsetDateTime,
}

/// What the CLI needs to split sessions like the service does: the
/// organization's rules, the tag names and the values you may see, your
/// own rules and attributes, the price table, your submissions and the
/// open request to submit. `tc` reads exactly this answer; its tests run
/// against the real service so the two cannot drift.
#[utoipa::path(
    get,
    path = "/me/context",
    tag = "sign-in",
    responses((status = OK, body = Context)),
)]
pub(super) async fn context(
    State(state): State<AppState>,
    member: Member,
) -> Result<Json<Context>, ApiError> {
    let log = Log::load(&state, member.organization_id).await?;
    let now = OffsetDateTime::now_utc();
    let fold = log.fold(now)?;
    let person = member.person()?;
    let mut names = Vec::new();
    for (kind, list) in [
        (
            tags::Kind::Tag,
            tags::names(&state.db, member.organization_id, tags::Kind::Tag).await?,
        ),
        (
            tags::Kind::Attribute,
            tags::names(&state.db, member.organization_id, tags::Kind::Attribute).await?,
        ),
    ] {
        names.extend(list.into_iter().map(|(name, built_in)| NameView {
            name,
            kind,
            built_in,
        }));
    }
    let organization = super::organization(&state.db, member.organization_id).await?;
    let rules = rules::views(&fold, Some(&person));
    let contract_keys: Vec<tokencontroller_core::TagValue> = rules
        .iter()
        .filter(|rule| rule.tag_name == "contract")
        .filter_map(|rule| rule.key.as_deref())
        .filter_map(|key| tokencontroller_core::TagValue::new(key).ok())
        .collect();
    let mut tag_values = tags::values_view(&log, &fold, &person);
    tag_values.extend(tags::contract_terms_view(
        &log,
        &fold,
        &person,
        &contract_keys,
    ));
    let mut submissions: Vec<SubmissionView> = fold
        .submissions()
        .iter()
        .filter(|submission| submission.person == person)
        .map(|submission| crate::submissions::view(&fold, submission))
        .collect();
    submissions.sort_by(|a, b| b.to.cmp(&a.to).then(b.from.cmp(&a.from)));
    let today = tokencontroller_core::price::date_of(now);
    let asked_to_submit =
        crate::submissions::requests(&state, member.organization_id, &fold, &person)
            .await?
            .into_iter()
            .filter(|request| !request.done && request.until >= today)
            .min_by_key(|request| request.until);
    Ok(Json(Context {
        organization: super::summary(&state.db, member.organization_id).await?,
        person: person.to_string(),
        reporting_currency: organization.reporting_currency,
        cutoff: fold.cutoff().map(crate::dates::text),
        rules,
        names,
        tag_values,
        attribute_values: tags::attributes::values_view(&log, &fold),
        attributes: tags::attributes::attributes_of(
            &fold,
            &person,
            tokencontroller_core::price::date_of(now),
        ),
        price_table: crate::price_table::rows_view(&log, &fold),
        submissions,
        asked_to_submit,
        as_of: fold.as_of(),
    }))
}

/// Where one of your own sessions ran: what the rules on a feature read.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleMatchRequest {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pull_request_title: Option<String>,
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// The feature the rules give a session of yours from that place, as a
/// submit of it now would split it; all `null` when no rule gives one.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RuleMatch {
    /// The feature's key, such as `KD-214`.
    pub feature: Option<String>,
    /// The rule that gave it, such as `key in branch`.
    pub rule: Option<String>,
    /// The contract the feature's defaults bring, with its key, provider
    /// and kind only.
    pub contract: Option<TagValueView>,
}

/// Which feature a rule gives one of your own sessions, from its branch,
/// pull request title and working directory. Only what a submit of that
/// session would show you: the feature's key, the rule's name and the
/// contract the feature brings, never the feature's title or other values.
/// `tc` asks this before it shows or submits a session, since the context
/// holds only the values you may view (ADR 0049).
#[utoipa::path(
    post,
    path = "/me/rule-match",
    tag = "sign-in",
    request_body = RuleMatchRequest,
    responses(
        (status = OK, body = RuleMatch),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
pub(super) async fn rule_match(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<RuleMatchRequest>,
) -> Result<Json<RuleMatch>, ApiError> {
    member.require_person()?;
    let log = Log::load(&state, member.organization_id).await?;
    let now = OffsetDateTime::now_utc();
    let fold = log.fold(now)?;
    let asked = tokencontroller_core::Message {
        session_id: tokencontroller_core::SessionId::new("rule-match")
            .map_err(|error| ApiError::Internal(error.into()))?,
        message_id: tokencontroller_core::MessageId::new("rule-match")
            .map_err(|error| ApiError::Internal(error.into()))?,
        person: member.person()?,
        model: tokencontroller_core::ModelRef::unreported("rule-match"),
        tokens: None,
        at: now,
        agent_harness: String::new(),
        agent_name: None,
        reported_cost: None,
        tags: tokencontroller_core::Tags::new(),
        signals: tokencontroller_core::Signals {
            branch: request.branch,
            pull_request_title: request.pull_request_title,
            working_directory: request.working_directory,
            ..Default::default()
        },
        session: tokencontroller_core::SessionFacts::default(),
        received: None,
    };
    let found = fold.feature_match(&asked);
    Ok(Json(RuleMatch {
        feature: found.as_ref().map(|found| found.feature.to_string()),
        rule: found.as_ref().map(|found| found.rule.clone()),
        contract: found
            .and_then(|found| found.contract)
            .and_then(|key| tags::contract_term_view(&log, &fold, &key)),
    }))
}
