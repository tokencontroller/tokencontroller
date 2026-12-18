//! Reports (docs: Reference > API > Reports, Report > Deviation): `C(F, w)`
//! grouped by any tag or attribute name, plan against cost with its
//! deviation, the forecast for the next range, and saved reports. Every
//! report reads the log as of a moment, answers inside the caller's view
//! grants and is computed by the core; this area only cuts, groups,
//! converts and formats.
//!
//! Owner: the reports work. Keep this area's code and routes in this
//! folder.

pub mod csv;
mod plan_usage;

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use tokencontroller_core::state::Line;
use tokencontroller_core::{
    ContractKind, Currency, DateRange, EventId, ExchangeRate, FeeSplitBy, Filter, Money,
    State as Fold, TagName, TagValue, Tags,
};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;
use crate::events::{self, Log, access, json, prefix};
use crate::messages::{Submitted, submitted};
use crate::sign_in::{Caller, CredentialKind, Member};

/// This area's routes, relative to `/api/v1`.
#[must_use]
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(cost_report))
        .routes(routes!(deviation_report))
        .routes(routes!(forecast_report))
        .routes(routes!(list_saved, save_report))
}

/// How many past windows a forecast averages.
const FORECAST_WINDOWS: u64 = 3;

/// What every report takes.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportQuery {
    /// The first day, `YYYY-MM-DD`, in UTC.
    #[param(example = "2026-03-01")]
    pub from: Option<String>,
    /// The last day, `YYYY-MM-DD`, in UTC.
    #[param(example = "2026-03-31")]
    pub to: Option<String>,
    /// The moment up to which the log is read; default now.
    #[param(example = "2026-04-01T00:00:00Z")]
    pub as_of: Option<String>,
    /// A tag or attribute name, or `person`, `label`, `agent_harness`,
    /// `agent_name`, `model` or `day`.
    #[param(example = "project")]
    pub by: Option<String>,
    /// A filter, such as `client:acme,team:web`: tag or attribute names,
    /// `person` and `contract`. The cost report also takes
    /// `agent_harness`, `agent_name`, `model` and `label`. Any other name
    /// is refused with the names there are.
    #[param(example = "client:acme")]
    pub filter: Option<String>,
    /// `true` shows approved messages only.
    pub approved: Option<bool>,
    /// Show money in another currency, such as `EUR`.
    #[param(example = "EUR")]
    pub currency: Option<String>,
    /// `money` (the default) or `share`.
    #[param(example = "money")]
    pub view: Option<String>,
    /// `csv` for a CSV file instead of JSON.
    #[param(example = "csv")]
    pub format: Option<String>,
}

/// One row of the cost report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CostRow {
    /// The value of the grouping, or `null` for lines without it.
    pub key: Option<String>,
    /// The title of the value on record, such as `Acme GmbH` for client
    /// `acme`, when the grouping is a tag or attribute name and the value
    /// has one.
    #[schema(example = "Acme GmbH")]
    pub title: Option<String>,
    #[schema(example = "700.00")]
    pub amount: String,
    /// The row's cost with every digit it has, such as `0.1024`: `amount`
    /// is rounded to the cent and rows rounded on their own need not add
    /// up to `total`, which sums the unrounded costs. Money, also in the
    /// share view.
    #[schema(example = "700.00")]
    pub amount_exact: String,
    /// The row's share of the total, a decimal fraction.
    #[schema(example = "0.736842")]
    pub share: String,
    pub messages: usize,
    /// The row's share of fixed fees: the part of seat plans' fees and of
    /// provisioned throughput spread to this value, beside its cost and
    /// never in it. `null` when
    /// the grouping cannot hold fees, such as model or day.
    #[schema(example = "90.00")]
    pub seat_fees: Option<String>,
    /// The row's part of what bills have that no message explains, such as
    /// a pay-as-you-go bill with no usage sent: beside its cost and never
    /// in it. It carries only its contract, so it is on the contract's row,
    /// else on the row with no value. `null` when the grouping cannot hold
    /// it, such as model or day.
    #[schema(example = "20.00")]
    pub unexplained_bills: Option<String>,
    /// The part of `amount` a fixed fee in this report already pays: the
    /// price-table cost of messages on a seat plan, less their part of the
    /// plan's extra usage, and of messages of the provisioned models a
    /// cloud bill names. Left out of `with_fees`, so that usage counts
    /// once, inside the fee. `null` as `with_fees` is.
    #[schema(example = "400.00")]
    pub paid_by_fees: Option<String>,
    /// The cost less `paid_by_fees`, plus the seat fees and what no message
    /// explains: everything the row carries, such as what to invoice a
    /// client. The rows add up to what the bills charged plus the cost of
    /// usage no bill covers yet. `null` in the share view and when the
    /// grouping cannot hold fees.
    #[schema(example = "600.00")]
    pub with_fees: Option<String>,
}

/// Rows of a cost report in the making: the amount and the messages of
/// each group.
type Groups = BTreeMap<Option<String>, (Money, std::collections::BTreeSet<(String, String)>)>;

/// The cost report: `C(F, w)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CostReport {
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub as_of: OffsetDateTime,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub from: Date,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub to: Date,
    /// The filter the report answers: tags, and `agent_harness`,
    /// `agent_name`, `model` or `label` when sent.
    pub filter: BTreeMap<String, String>,
    pub by: Option<String>,
    #[schema(example = "USD")]
    pub currency: String,
    /// Set when the report is not in the currency asked for, because its
    /// exchange rate is not known yet: the amounts are in `currency`.
    pub missing_rate: Option<String>,
    /// `money` or `share`.
    pub view: String,
    #[schema(example = "950.00")]
    pub total: String,
    /// The total with every digit it has, the sum of the unrounded costs.
    #[schema(example = "950.00")]
    pub total_exact: String,
    pub rows: Vec<CostRow>,
    /// Messages in the filter and range with no counts; their cost is not
    /// in the total.
    pub count_errors: usize,
    /// The models of the messages not priced yet.
    pub not_priced_models: Vec<String>,
    /// Messages in the filter and range not priced yet, with their token
    /// counts: their cost is not in the total.
    pub not_priced_yet: NotPricedYet,
    /// Token kinds with tokens and no price row, left out of the total
    /// while the rest of each message is priced.
    pub unpriced_kinds: Vec<String>,
    /// The part of the total under a flat contract, paid by its fee: "on
    /// a plan". The rest is under metered contracts or none.
    pub on_a_plan: String,
    /// The part of the total under metered contracts, paid per token.
    pub metered: String,
    /// The part of the total with no contract yet.
    pub no_contract: String,
    /// Fixed fees whose bill starts in the range: the fees of flat
    /// contracts, such as seat plans, and the fees metered bills give of
    /// their own, such as a cloud's provisioned throughput (ADR 0043),
    /// spread over the filter by each value's share of the contract's
    /// usage or by the contract's fixed shares (ADR 0033, ADR 0040).
    /// Beside the total, never in it.
    #[schema(example = "270.00")]
    pub seat_fees: String,
    /// What the bills whose range starts in the range have that no message
    /// explains, by their check, in the filter: the money paid that no
    /// usage accounts for yet. Beside the total, never in it.
    #[schema(example = "20.00")]
    pub unexplained_bills: String,
    /// Each seat plan's fee in `seat_fees` and what it was spread over, so
    /// a reader can tell a fee that follows usage from fixed shares.
    pub seat_fee_plans: Vec<SeatFeePlan>,
    /// The part of `total` the fixed fees (seat plans, provisioned
    /// throughput) already pay, the total of the rows' `paid_by_fees`.
    #[schema(example = "400.00")]
    pub paid_by_fees: String,
    /// `total` less `paid_by_fees`, plus `seat_fees` and
    /// `unexplained_bills`: all the money of the range in the filter, each
    /// message once, the total of the rows' `with_fees`.
    #[schema(example = "770.00")]
    pub with_fees: String,
}

/// One contract's fixed fee in a cost report and how it was split: a seat
/// plan's fee, or a metered bill's own fee such as provisioned throughput
/// (ADR 0043).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatFeePlan {
    /// The contract, such as `claude-team` or `aws_bedrock`.
    #[schema(example = "claude-team")]
    pub contract: String,
    /// `flat` for a seat plan's fee; `metered` for a fee a metered bill
    /// gives of its own, such as a cloud's provisioned throughput.
    #[schema(example = "flat")]
    pub contract_kind: String,
    /// `usage`: by the cost of the plan's own messages; `all_usage`: by the
    /// cost of all messages, a chat-only plan's choice; `fixed`: by fixed
    /// shares; `unsplit`: no messages of its own, unassigned overhead.
    #[schema(example = "usage")]
    pub split: String,
    /// The fee in the report, or in the share view its share of
    /// `seat_fees`.
    #[schema(example = "200.00")]
    pub fee: String,
    /// The tag or attribute name fixed shares are on, such as `client`.
    pub fixed_by: Option<String>,
    /// When spread by usage: the cost of the usage it was spread over.
    /// `null` for fixed shares or an unsplit fee, in the share view, or
    /// when part of that usage is not the caller's to see.
    #[schema(example = "300.00")]
    pub base: Option<String>,
    /// When spread by usage: how many people sent that usage. `null` as
    /// `base` is.
    #[schema(example = 1)]
    pub people: Option<usize>,
    /// Whether `base` is above zero but under 5 % of `fee`, so a few small
    /// runs decide where the whole fee goes (ADR 0040), for a seat plan's
    /// fee and a provisioned fee alike (ADR 0043). The screen warns and
    /// points to all usage or fixed shares, or to the provisioned models.
    /// `false` where `base` is `null`.
    pub thin_base: bool,
    /// Whether the plan is set to follow all usage, a chat-only plan's
    /// choice, as of the report: an `unsplit` fee of such a plan had no
    /// usage at all that month, not merely none of its own.
    pub follows_all_usage: bool,
}

/// A seat plan's fee in the making: the fee, the cost it was spread over,
/// the people who sent that usage and whether any part was hidden.
#[derive(Default)]
struct PlanFee {
    fee: i64,
    base: i64,
    people: std::collections::BTreeSet<String>,
    hidden: bool,
}

/// The messages of a report that are not priced yet, never a silent zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct NotPricedYet {
    pub messages: usize,
    /// Their tokens by kind.
    pub tokens: BTreeMap<String, u64>,
}

/// One row of the deviation report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeviationRow {
    pub key: Option<String>,
    pub filter: BTreeMap<String, String>,
    /// `P(F, w)`, or `null` when nothing is planned.
    pub plan: Option<String>,
    pub cost: String,
    /// Plan minus cost; positive is favourable.
    pub deviation: Option<String>,
    pub favourable: Option<bool>,
    /// `scope`, `trouble` or `estimate_itself`, from the classifier.
    pub label: Option<String>,
}

/// The deviation report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeviationReport {
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub as_of: OffsetDateTime,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub from: Date,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub to: Date,
    pub filter: BTreeMap<String, String>,
    pub by: Option<String>,
    pub currency: String,
    /// Set when the report is not in the currency asked for, because its
    /// exchange rate is not known yet: the amounts are in `currency`.
    pub missing_rate: Option<String>,
    pub rows: Vec<DeviationRow>,
}

/// One past window of a forecast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PastWindow {
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub from: Date,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub to: Date,
    pub cost: String,
}

/// One row of the forecast report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ForecastRow {
    pub key: Option<String>,
    pub filter: BTreeMap<String, String>,
    pub forecast: String,
    pub past: Vec<PastWindow>,
}

/// The forecast report: the cost per day over the past windows times the
/// days of the next range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ForecastReport {
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub as_of: OffsetDateTime,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub from: Date,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub to: Date,
    pub filter: BTreeMap<String, String>,
    pub by: Option<String>,
    pub currency: String,
    /// Set when the report is not in the currency asked for, because its
    /// exchange rate is not known yet: the amounts are in `currency`.
    pub missing_rate: Option<String>,
    pub rows: Vec<ForecastRow>,
}

/// A saved report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SavedReport {
    pub id: String,
    pub name: String,
    pub filter: BTreeMap<String, String>,
    pub by: Option<String>,
    #[serde(with = "crate::dates::option_day")]
    #[schema(value_type = Option<String>, format = Date)]
    pub from: Option<Date>,
    #[serde(with = "crate::dates::option_day")]
    #[schema(value_type = Option<String>, format = Date)]
    pub to: Option<Date>,
    pub created_by: String,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

/// A report to save.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewSavedReport {
    pub name: String,
    #[serde(default)]
    pub filter: BTreeMap<String, String>,
    pub by: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// What a report groups by.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Grouping {
    Tag(TagName),
    Person,
    Label,
    AgentHarness,
    AgentName,
    Model,
    Day,
}

impl Grouping {
    fn parse(by: Option<&str>) -> Result<Option<Self>, ApiError> {
        let Some(by) = by.map(str::trim).filter(|by| !by.is_empty()) else {
            return Ok(None);
        };
        Ok(Some(match by {
            "person" => Self::Person,
            "label" => Self::Label,
            "agent_harness" => Self::AgentHarness,
            "agent_name" => Self::AgentName,
            "model" => Self::Model,
            "day" => Self::Day,
            name => Self::Tag(json::tag_name(name)?),
        }))
    }

    fn word(&self) -> String {
        match self {
            Self::Tag(name) => name.to_string(),
            Self::Person => "person".to_owned(),
            Self::Label => "label".to_owned(),
            Self::AgentHarness => "agent_harness".to_owned(),
            Self::AgentName => "agent_name".to_owned(),
            Self::Model => "model".to_owned(),
            Self::Day => "day".to_owned(),
        }
    }
}

/// The agent harness and name of every message, for grouping.
fn agents(fold: &Fold) -> BTreeMap<(String, String), (String, Option<String>)> {
    fold.messages()
        .map(|recorded| {
            (
                (
                    recorded.value.session_id.to_string(),
                    recorded.value.message_id.to_string(),
                ),
                (
                    recorded.value.agent_harness.clone(),
                    recorded.value.agent_name.clone(),
                ),
            )
        })
        .collect()
}

fn key_of(
    line: &Line,
    grouping: &Grouping,
    agents: &BTreeMap<(String, String), (String, Option<String>)>,
) -> Option<String> {
    match grouping {
        Grouping::Tag(name) => line.tags.get(name).map(|value| value.as_str().to_owned()),
        Grouping::Person => Some(line.person.as_str().to_owned()),
        Grouping::Label => Some(line.label.as_str().to_owned()),
        Grouping::AgentHarness => agents
            .get(&(line.session_id.to_string(), line.message_id.to_string()))
            .map(|(harness, _)| harness.clone()),
        Grouping::AgentName => agents
            .get(&(line.session_id.to_string(), line.message_id.to_string()))
            .and_then(|(_, name)| name.clone()),
        Grouping::Model => Some(line.model.to_string()),
        Grouping::Day => Some(crate::dates::text(
            line.at.to_offset(time::UtcOffset::UTC).date(),
        )),
    }
}

/// Filter names that select messages by what no tag holds, as the cost
/// report groups by them. Only the cost report takes them.
const LINE_FILTERS: [&str; 4] = ["agent_harness", "agent_name", "label", "model"];

/// A report's filter: the tags, and what each message must be beside them.
struct ReportFilter {
    tags: Filter,
    lines: Vec<(Grouping, String)>,
}

impl ReportFilter {
    /// Reads `name:value,…`, refusing a name that is neither a tag or
    /// attribute name on record, `person`, `contract` nor a line filter,
    /// with the names there are.
    fn parse(text: Option<&str>, known: &[String]) -> Result<Self, ApiError> {
        let mut tag_parts = Vec::new();
        let mut lines = Vec::new();
        for part in text
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            match part.split_once([':', '=']) {
                Some((name, value)) if LINE_FILTERS.contains(&name.trim()) => {
                    if let Some(grouping) = Grouping::parse(Some(name))? {
                        lines.push((grouping, value.trim().to_owned()));
                    }
                }
                _ => tag_parts.push(part),
            }
        }
        let tags = json::filter(Some(&tag_parts.join(",")))?;
        for (name, _) in tags.0.iter() {
            let built_in = name.as_str() == "person" || *name == TagName::contract();
            if !built_in && !known.iter().any(|known| known == name.as_str()) {
                let mut names: Vec<&str> = known.iter().map(String::as_str).collect();
                names.extend(["person", "contract"]);
                names.extend(LINE_FILTERS);
                names.sort_unstable();
                names.dedup();
                return Err(ApiError::BadRequest(format!(
                    "{name} is not a filter name; use one of: {}",
                    names.join(", ")
                )));
            }
        }
        Ok(Self { tags, lines })
    }

    /// The whole filter as an answer names it: the tags, and the line
    /// filters by their names, so a narrowed total never reads as the
    /// whole organization.
    fn echo(&self) -> BTreeMap<String, String> {
        let mut named = json::tags_map(&self.tags.0);
        for (grouping, value) in &self.lines {
            named.insert(grouping.word(), value.clone());
        }
        named
    }

    /// Whether a line is one of the messages the line filters select: a
    /// model matches by its report key (`openai/gpt-6.2-sol`) or its name.
    fn selects(
        &self,
        line: &Line,
        agents: &BTreeMap<(String, String), (String, Option<String>)>,
    ) -> bool {
        self.lines.iter().all(|(grouping, value)| {
            key_of(line, grouping, agents).as_deref() == Some(value.as_str())
                || (*grouping == Grouping::Model && line.model.model == *value)
        })
    }
}

/// The lines of the fold the caller may view, in the filter and range.
fn visible<'a>(
    fold: &'a Fold,
    person: &TagValue,
    filter: &'a Filter,
    window: DateRange,
    approved: bool,
) -> Vec<&'a Line> {
    fold.select(filter, window)
        .filter(|line| access::can_view(fold, person, &line.tags))
        .filter(|line| !approved || submitted(fold, &line.person, line.at) == Submitted::Approved)
        .collect()
}

/// Everything a report call shares: the fold, the caller, the range and
/// how money is shown.
struct Setup {
    fold: Fold,
    person: TagValue,
    as_of: OffsetDateTime,
    window: DateRange,
    filter: Filter,
    /// What each message must be beside its tags, such as its agent
    /// harness. Only the cost report takes it.
    lines: ReportFilter,
    grouping: Option<Grouping>,
    currency: Currency,
    rate: tokencontroller_core::ExchangeRate,
    /// Why the report is not in the currency asked for: no rate yet.
    missing_rate: Option<String>,
    share: bool,
}

/// A report's currency and rate: the one asked for, or, while its rate is
/// missing, the fold's own with a note that says why. A missing rate never
/// blanks a report.
fn currency_and_rate(
    fold_currency: Currency,
    asked: Currency,
    rate: Result<tokencontroller_core::ExchangeRate, crate::bills::rates::RateError>,
) -> (Currency, tokencontroller_core::ExchangeRate, Option<String>) {
    match rate {
        Ok(rate) => (asked, rate, None),
        Err(error) => {
            let day = match &error {
                crate::bills::rates::RateError::Missing { day, .. } => {
                    format!(" for {}", crate::dates::text(*day))
                }
                _ => String::new(),
            };
            let note = format!(
                "There is no exchange rate from {fold_currency} to {asked}{day} yet, so amounts are in {fold_currency}. The daily rate refresh brings it."
            );
            (
                fold_currency,
                tokencontroller_core::ExchangeRate::identity(fold_currency),
                Some(note),
            )
        }
    }
}

impl Setup {
    /// The title on record of a row's value, when the grouping is a tag or
    /// attribute name, such as `Acme GmbH` for client `acme`.
    fn title_of(&self, key: Option<&String>) -> Option<String> {
        let Some(Grouping::Tag(name)) = &self.grouping else {
            return None;
        };
        let value = TagValue::new(key?).ok()?;
        let values = self.fold.values();
        values
            .tag_value(name, &value)
            .and_then(|record| record.title.clone())
            .or_else(|| {
                values
                    .attribute_value(name, &value)
                    .and_then(|record| record.title.clone())
            })
    }

    async fn new(state: &AppState, caller: &Caller, query: &ReportQuery) -> Result<Self, ApiError> {
        let person = caller.person()?;
        let as_of = crate::dates::as_of(query.as_of.as_deref())?;
        let window = crate::dates::range(query.from.as_deref(), query.to.as_deref())?;
        let known = crate::tags::known_names(&state.db, caller.organization_id).await?;
        let lines = ReportFilter::parse(query.filter.as_deref(), &known)?;
        let filter = lines.tags.clone();
        let grouping = Grouping::parse(query.by.as_deref())?;
        let log = Log::load(state, caller.organization_id).await?;
        let fold = log.fold(as_of)?;
        let currency = match query.currency.as_deref().map(str::trim) {
            Some(code) if !code.is_empty() => Currency::new(&code.to_ascii_uppercase())
                .map_err(|_| ApiError::BadRequest(format!("{code:?} is not a currency code")))?,
            _ => {
                crate::organizations::reporting_currency(&state.db, caller.organization_id).await?
            }
        };
        let rate =
            crate::bills::rates::between(&state.db, fold.currency(), currency, window.to).await?;
        // A CSV file has no place for the note, so a download without the
        // rate is refused rather than given in another currency unsaid.
        if crate::reports::csv::wants_csv(query.format.as_deref())
            && let Err(error) = &rate
        {
            return Err(ApiError::Conflict(error.to_string()));
        }
        let (currency, rate, missing_rate) = currency_and_rate(fold.currency(), currency, rate);
        let share = match query.view.as_deref().map(str::trim) {
            None | Some("" | "money") => false,
            Some("share") => true,
            Some(other) => {
                return Err(ApiError::BadRequest(format!(
                    "{other:?} is not a view; use money or share"
                )));
            }
        };
        Ok(Self {
            fold,
            person,
            as_of,
            window,
            filter,
            lines,
            grouping,
            currency,
            rate,
            missing_rate,
            share,
        })
    }

    /// An amount in the report's currency, as text.
    fn money(&self, amount: Money) -> Result<String, ApiError> {
        let converted = self
            .rate
            .convert(amount)
            .map_err(|error| ApiError::Internal(error.into()))?;
        Ok(json::money(converted))
    }

    /// An amount in the report's currency with every digit it has.
    fn money_full(&self, amount: Money) -> Result<String, ApiError> {
        let converted = self
            .rate
            .convert(amount)
            .map_err(|error| ApiError::Internal(error.into()))?;
        Ok(json::money_full(converted))
    }

    /// Refuses the line filters for a report other than the cost report.
    fn tags_only(&self, report: &str) -> Result<(), ApiError> {
        match self.lines.lines.first() {
            Some((grouping, _)) => Err(ApiError::BadRequest(format!(
                "the {report} report filters by tag, attribute, person or contract; {} filters the cost report only",
                grouping.word()
            ))),
            None => Ok(()),
        }
    }

    /// The filter of one row: the report's filter plus the row's value.
    fn row_filter(&self, key: Option<&str>) -> Result<Filter, ApiError> {
        let mut tags = self.filter.0.clone();
        if let (Some(grouping), Some(key)) = (&self.grouping, key) {
            match grouping {
                Grouping::Tag(name) => {
                    tags.insert(name.clone(), json::tag_value(name.as_str(), key)?);
                }
                Grouping::Person => {
                    tags.insert(TagName::person(), json::tag_value("person", key)?);
                }
                _ => {}
            }
        }
        Ok(Filter(tags))
    }

    /// The cost of the visible lines per value of the grouping.
    fn costs_by_key(&self, approved: bool) -> Result<BTreeMap<Option<String>, Money>, ApiError> {
        let agents = agents(&self.fold);
        let mut costs: BTreeMap<Option<String>, Money> = BTreeMap::new();
        for line in visible(
            &self.fold,
            &self.person,
            &self.filter,
            self.window,
            approved,
        ) {
            let key = self
                .grouping
                .as_ref()
                .and_then(|grouping| key_of(line, grouping, &agents));
            let sum = costs
                .entry(key)
                .or_insert_with(|| Money::zero(self.fold.currency()));
            *sum = sum
                .checked_add(line.amount)
                .map_err(|error| ApiError::Internal(error.into()))?;
        }
        Ok(costs)
    }

    /// The values of the grouping among the visible lines, in order.
    fn keys(&self, approved: bool) -> Vec<Option<String>> {
        let Some(grouping) = &self.grouping else {
            return vec![None];
        };
        let agents = agents(&self.fold);
        let mut keys: Vec<Option<String>> = Vec::new();
        for line in visible(
            &self.fold,
            &self.person,
            &self.filter,
            self.window,
            approved,
        ) {
            let key = key_of(line, grouping, &agents);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys.sort();
        keys
    }
}

/// A share of a total as a decimal fraction with six places.
fn share_text(part: i64, total: i64) -> String {
    if total <= 0 {
        return "0".to_owned();
    }
    let part = u64::try_from(part).unwrap_or(0);
    let total = u64::try_from(total).unwrap_or(1);
    crate::splits::fraction_text(part, total)
}

/// `C(F, w)`: the cost of a filter over a range, grouped by any tag or
/// attribute name. Answers inside the caller's view grants.
#[utoipa::path(
    get,
    path = "/reports/cost",
    tag = "reports",
    params(ReportQuery),
    responses(
        (status = OK, description = "The report, as JSON or CSV", content((CostReport = "application/json"), (String = "text/csv"))),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
    ),
)]
async fn cost_report(
    State(state): State<AppState>,
    member: Member,
    Query(query): Query<ReportQuery>,
) -> Result<Response, ApiError> {
    let report = cost(&state, &member, &query).await?;
    if !csv::wants_csv(query.format.as_deref()) {
        return Ok(axum::response::IntoResponse::into_response(Json(report)));
    }
    Ok(cost_csv(&report)
        .map_err(|error| ApiError::Internal(error.into()))?
        .into_download("cost.csv"))
}

/// The cost report as a CSV file: its rows, then the lines under them
/// (plan decision 12): the total, the total by the kind of contract its
/// messages ran under, and the messages not priced yet, whose cost is not
/// in the total.
fn cost_csv(report: &CostReport) -> Result<csv::Csv, serde_json::Error> {
    let mut file = csv::from_rows(
        &[
            ("key", "/key"),
            ("title", "/title"),
            ("amount", "/amount"),
            ("share", "/share"),
            ("messages", "/messages"),
            ("seat_fees", "/seat_fees"),
            ("unexplained_bills", "/unexplained_bills"),
            ("paid_by_fees", "/paid_by_fees"),
            ("with_fees", "/with_fees"),
        ],
        &report.rows,
    )?;
    let empty = String::new;
    file.row([
        "total".to_owned(),
        empty(),
        report.total.clone(),
        empty(),
        empty(),
        report.seat_fees.clone(),
        report.unexplained_bills.clone(),
        report.paid_by_fees.clone(),
        report.with_fees.clone(),
    ]);
    for (key, amount) in [
        ("on a plan", &report.on_a_plan),
        ("metered", &report.metered),
        ("no contract", &report.no_contract),
    ] {
        file.row([
            key.to_owned(),
            empty(),
            amount.clone(),
            empty(),
            empty(),
            empty(),
            empty(),
            empty(),
            empty(),
        ]);
    }
    file.row([
        "not priced yet".to_owned(),
        empty(),
        empty(),
        empty(),
        report.not_priced_yet.messages.to_string(),
        empty(),
        empty(),
        empty(),
        empty(),
    ]);
    Ok(file)
}

/// The visible lines summed per value of the grouping, with their total.
fn grouped(setup: &Setup, lines: &[&Line]) -> Result<(Groups, Money), ApiError> {
    let agents = agents(&setup.fold);
    let mut groups: Groups = BTreeMap::new();
    let mut total = Money::zero(setup.fold.currency());
    for line in lines {
        let key = setup
            .grouping
            .as_ref()
            .and_then(|grouping| key_of(line, grouping, &agents));
        let entry = groups.entry(key).or_insert_with(|| {
            (
                Money::zero(setup.fold.currency()),
                std::collections::BTreeSet::new(),
            )
        });
        entry.0 = entry
            .0
            .checked_add(line.amount)
            .map_err(|error| ApiError::Internal(error.into()))?;
        entry
            .1
            .insert((line.session_id.to_string(), line.message_id.to_string()));
        total = total
            .checked_add(line.amount)
            .map_err(|error| ApiError::Internal(error.into()))?;
    }
    Ok((groups, total))
}

/// The cost report for a caller, as the endpoint and the MCP server
/// compute it.
///
/// # Errors
///
/// [`ApiError::BadRequest`] for a query that cannot be read, or whatever
/// loading the log fails with.
pub async fn cost(
    state: &AppState,
    caller: &Caller,
    query: &ReportQuery,
) -> Result<CostReport, ApiError> {
    let setup = Setup::new(state, caller, query).await?;
    let approved = query.approved == Some(true);
    let agents = agents(&setup.fold);
    let selects = |line: &&Line| setup.lines.selects(line, &agents);
    let mut lines = visible(
        &setup.fold,
        &setup.person,
        &setup.filter,
        setup.window,
        approved,
    );
    lines.retain(selects);
    let (mut groups, total) = grouped(&setup, &lines)?;
    // Every figure over the rows follows the same lines as the rows: what
    // the caller may view, never the whole organization's.
    let cost = setup
        .fold
        .cost_of(lines.iter().copied())
        .map_err(|error| ApiError::Internal(error.into()))?;
    let kinds = setup
        .fold
        .contract_kinds_of(lines.iter().copied())
        .map_err(|error| ApiError::Internal(error.into()))?;
    let rates = bill_rates(state, &setup.fold).await?;
    let beside = beside_cost(&setup, &rates, &lines, &mut groups)?;
    let kind_total = |kind: Option<ContractKind>| {
        kinds
            .iter()
            .find(|(group, _)| *group == kind)
            .map_or_else(|| Money::zero(setup.fold.currency()), |(_, amount)| *amount)
    };
    let part = |amount: Money| {
        if setup.share {
            Ok(share_text(amount.nanos(), total.nanos()))
        } else {
            setup.money(amount)
        }
    };
    let mut rows = Vec::with_capacity(groups.len());
    for (key, (amount, messages)) in &groups {
        let (paid_by_fees, with_fees) = beside.row(&setup, key.as_ref(), *amount)?;
        rows.push(CostRow {
            key: key.clone(),
            title: setup.title_of(key.as_ref()),
            amount: part(*amount)?,
            amount_exact: setup.money_full(*amount)?,
            share: share_text(amount.nanos(), total.nanos()),
            messages: messages.len(),
            seat_fees: beside.fees.row(&setup, key.as_ref())?,
            unexplained_bills: beside.unexplained.row(&setup, key.as_ref())?,
            paid_by_fees,
            with_fees,
        });
    }
    Ok(CostReport {
        as_of: setup.as_of,
        from: setup.window.from,
        to: setup.window.to,
        filter: setup.lines.echo(),
        by: setup.grouping.as_ref().map(Grouping::word),
        currency: setup.currency.code(),
        missing_rate: setup.missing_rate.clone(),
        view: if setup.share { "share" } else { "money" }.to_owned(),
        total: setup.money(total)?,
        total_exact: setup.money_full(total)?,
        rows,
        count_errors: cost.count_errors.len(),
        not_priced_models: cost
            .not_priced_models
            .iter()
            .map(ToString::to_string)
            .collect(),
        not_priced_yet: not_priced_yet(&cost),
        unpriced_kinds: cost
            .unpriced_kinds
            .iter()
            .map(ToString::to_string)
            .collect(),
        on_a_plan: part(cost.on_a_plan)?,
        metered: part(kind_total(Some(ContractKind::Metered)))?,
        no_contract: part(kind_total(None))?,
        seat_fees: setup.money(beside.fees.total)?,
        seat_fee_plans: beside.fees.plans(&setup)?,
        unexplained_bills: setup.money(beside.unexplained.total)?,
        paid_by_fees: setup.money(beside.paid_total)?,
        with_fees: setup.money(beside.with_fees(total)?)?,
    })
}

/// What a cost report shows beside the cost of its lines.
struct Beside {
    fees: SeatFees,
    unexplained: SeatFees,
    /// What plan fees pay of each row's cost, and in all.
    paid: BTreeMap<Option<String>, Money>,
    paid_total: Money,
}

/// The seat fees, what bills leave unexplained and what plan fees pay of
/// the cost, with a row in `groups` for each value the first two reach.
fn beside_cost(
    setup: &Setup,
    rates: &BTreeMap<EventId, ExchangeRate>,
    lines: &[&Line],
    groups: &mut Groups,
) -> Result<Beside, ApiError> {
    // Seat fees and what bills leave unexplained belong to no agent,
    // model or label: a line filter leaves them out.
    if !setup.lines.lines.is_empty() {
        return Ok(Beside {
            fees: SeatFees::of_parts(setup, std::iter::empty())?,
            unexplained: SeatFees::of_parts(setup, std::iter::empty())?,
            paid: BTreeMap::new(),
            paid_total: Money::zero(setup.fold.currency()),
        });
    }
    let fees = SeatFees::of(setup, rates)?;
    fees.add_rows(groups, setup.fold.currency());
    let unexplained = SeatFees::of_parts(setup, unexplained_parts(setup, rates)?)?;
    unexplained.add_rows(groups, setup.fold.currency());
    let fee_bills = plan_usage::fee_bills(setup, rates)?;
    let (paid, paid_total) = plan_usage::paid_by_fees(setup, lines, &fee_bills)?;
    Ok(Beside {
        fees,
        unexplained,
        paid,
        paid_total,
    })
}

/// Cost, seat fees and what no message explains, added up.
fn added(cost: Money, fees: Money, open: Money) -> Result<Money, ApiError> {
    cost.checked_add(fees)
        .and_then(|sum| sum.checked_add(open))
        .map_err(|error| ApiError::Internal(error.into()))
}

impl Beside {
    /// A row's `paid_by_fees` and `with_fees`: its cost less what plan
    /// fees pay of it, with its seat fees and what no message explains.
    /// Both `None` in the share view and where the grouping cannot hold
    /// fees.
    fn row(
        &self,
        setup: &Setup,
        key: Option<&String>,
        amount: Money,
    ) -> Result<(Option<String>, Option<String>), ApiError> {
        let (Some(fee), Some(open)) = (self.fees.row_money(key), self.unexplained.row_money(key))
        else {
            return Ok((None, None));
        };
        if setup.share {
            return Ok((None, None));
        }
        let paid = self
            .paid
            .get(&key.cloned())
            .copied()
            .unwrap_or_else(|| Money::zero(setup.fold.currency()));
        let beyond = amount
            .checked_sub(paid)
            .map_err(|error| ApiError::Internal(error.into()))?;
        Ok((
            Some(setup.money(paid)?),
            Some(setup.money(added(beyond, fee, open)?)?),
        ))
    }

    /// The report's `with_fees`: its `total` less what plan fees pay, with
    /// all the fees and what no message explains.
    fn with_fees(&self, total: Money) -> Result<Money, ApiError> {
        let beyond = total
            .checked_sub(self.paid_total)
            .map_err(|error| ApiError::Internal(error.into()))?;
        added(beyond, self.fees.total, self.unexplained.total)
    }
}

/// Seat fees the caller may view: per value of the grouping, or `None`
/// when the grouping cannot hold fees, such as model or day, and their
/// total. A fee part goes to the value its tags carry; parts without one,
/// such as a month with no usage, are the `None` row: "not on a client".
struct SeatFees {
    by_key: Option<BTreeMap<Option<String>, Money>>,
    total: Money,
    plans: BTreeMap<(TagValue, FeeSplitBy), PlanFee>,
}

/// The rate of each bill in another currency than the fold's, to the
/// fold's, of the bill's last day; a bill whose rate is not known yet is
/// left out.
async fn bill_rates(
    state: &AppState,
    fold: &tokencontroller_core::State,
) -> Result<BTreeMap<EventId, ExchangeRate>, ApiError> {
    let mut rates = BTreeMap::new();
    for bill in fold.bills() {
        let currency = bill.value.amount.currency();
        if currency == fold.currency() {
            continue;
        }
        if let Ok(rate) =
            crate::bills::rates::between(&state.db, currency, fold.currency(), bill.value.range.to)
                .await?
        {
            rates.insert(bill.id.clone(), rate);
        }
    }
    Ok(rates)
}

/// A bill in the fold's currency, at its rate; `None` while that rate is
/// not known.
fn bill_in_fold(
    setup: &Setup,
    bill: &tokencontroller_core::Recorded<tokencontroller_core::Bill>,
    rates: &BTreeMap<EventId, ExchangeRate>,
) -> Result<Option<tokencontroller_core::Bill>, ApiError> {
    let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let rate = if bill.value.amount.currency() == setup.fold.currency() {
        ExchangeRate::identity(setup.fold.currency())
    } else {
        match rates.get(&bill.id) {
            Some(rate) => *rate,
            None => return Ok(None),
        }
    };
    let convert = |money: Money| rate.convert(money).map_err(internal);
    Ok(Some(tokencontroller_core::Bill {
        amount: convert(bill.value.amount)?,
        fee: bill.value.fee.map(convert).transpose()?,
        extra_usage: bill.value.extra_usage.map(convert).transpose()?,
        ..bill.value.clone()
    }))
}

/// What each bill whose range starts in the window has that no message
/// explains, as a part with only its contract, in the fold's currency: the
/// money paid that no usage accounts for yet. Bills in a currency with no
/// rate yet are left out.
fn unexplained_parts(
    setup: &Setup,
    rates: &BTreeMap<EventId, ExchangeRate>,
) -> Result<Vec<(Tags, Money)>, ApiError> {
    let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let mut parts = Vec::new();
    for bill in setup.fold.bills() {
        if !setup.window.contains(bill.value.range.from) {
            continue;
        }
        let Some(in_fold) = bill_in_fold(setup, bill, rates)? else {
            continue;
        };
        let check = setup.fold.reconcile(&in_fold).map_err(internal)?;
        if check.unexplained.nanos() <= 0 {
            continue;
        }
        let mut tags = Tags::new();
        tags.insert(TagName::contract(), check.contract.clone());
        if setup.filter.matches(&tags) {
            parts.push((tags, check.unexplained));
        }
    }
    Ok(parts)
}

impl SeatFees {
    fn of(setup: &Setup, rates: &BTreeMap<EventId, ExchangeRate>) -> Result<Self, ApiError> {
        let shares = setup
            .fold
            .fees_at(&setup.filter, setup.window, rates)
            .map_err(|error| ApiError::Internal(error.into()))?;
        let mut plans: BTreeMap<(TagValue, FeeSplitBy), PlanFee> = BTreeMap::new();
        for share in &shares {
            let plan = plans.entry((share.contract.clone(), share.by)).or_default();
            if !access::can_view(&setup.fold, &setup.person, &share.tags) {
                plan.hidden = true;
                continue;
            }
            plan.fee = plan.fee.saturating_add(share.amount.nanos());
            if let Some(base) = share.base {
                plan.base = plan.base.saturating_add(base.nanos());
            }
            if let Some(person) = share.tags.get(&TagName::person()) {
                plan.people.insert(person.as_str().to_owned());
            }
        }
        plans.retain(|_, plan| plan.fee != 0 || !plan.hidden);
        Ok(Self {
            plans,
            ..Self::of_parts(
                setup,
                shares.into_iter().map(|share| (share.tags, share.amount)),
            )?
        })
    }

    /// Parts beside the cost, each on its tags, grouped as the report is.
    fn of_parts(
        setup: &Setup,
        parts: impl IntoIterator<Item = (Tags, Money)>,
    ) -> Result<Self, ApiError> {
        let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
        let name = match &setup.grouping {
            None => None,
            Some(Grouping::Tag(name)) => Some(Some(name.clone())),
            Some(Grouping::Person) => Some(Some(TagName::person())),
            Some(_) => Some(None),
        };
        let mut by_key: BTreeMap<Option<String>, Money> = BTreeMap::new();
        let mut total = Money::zero(setup.fold.currency());
        for (tags, amount) in parts {
            if !access::can_view(&setup.fold, &setup.person, &tags) {
                continue;
            }
            let key = name
                .as_ref()
                .and_then(|name| name.as_ref())
                .and_then(|name| tags.get(name))
                .map(|value| value.as_str().to_owned());
            let sum = by_key
                .entry(key)
                .or_insert_with(|| Money::zero(setup.fold.currency()));
            *sum = sum.checked_add(amount).map_err(internal)?;
            total = total.checked_add(amount).map_err(internal)?;
        }
        let holds_fees = !matches!(name, Some(None));
        Ok(Self {
            by_key: holds_fees.then_some(by_key),
            total,
            plans: BTreeMap::new(),
        })
    }

    /// Each plan's fee as the report shows it, with its base where the
    /// caller may see all of it.
    fn plans(&self, setup: &Setup) -> Result<Vec<SeatFeePlan>, ApiError> {
        let currency = setup.fold.currency();
        let mut plans = Vec::with_capacity(self.plans.len());
        for ((contract, by), plan) in &self.plans {
            let fee = Money::from_nanos(plan.fee, currency);
            let base = Money::from_nanos(plan.base, currency);
            let spread = matches!(by, FeeSplitBy::Usage | FeeSplitBy::AllUsage);
            let open = spread && !plan.hidden && !setup.share;
            let terms = setup.fold.contracts().get(contract);
            let flat = terms.is_some_and(|terms| terms.kind == ContractKind::Flat);
            plans.push(SeatFeePlan {
                contract: contract.as_str().to_owned(),
                contract_kind: if flat { "flat" } else { "metered" }.to_owned(),
                split: by.as_str().to_owned(),
                fee: if setup.share {
                    share_text(fee.nanos(), self.total.nanos())
                } else {
                    setup.money(fee)?
                },
                fixed_by: terms
                    .and_then(|terms| terms.fee_shares.as_ref())
                    .filter(|_| *by == FeeSplitBy::Fixed)
                    .map(|shares| shares.by.to_string()),
                base: if open { Some(setup.money(base)?) } else { None },
                people: open.then_some(plan.people.len()),
                thin_base: open && tokencontroller_core::thin_base(fee, base),
                follows_all_usage: terms.is_some_and(|terms| terms.fee_follows_all_usage),
            });
        }
        Ok(plans)
    }

    /// Adds a row for each value with a fee part and no cost, such as a
    /// client with a fixed share and no usage.
    fn add_rows(&self, groups: &mut Groups, currency: Currency) {
        for key in self.by_key.iter().flat_map(BTreeMap::keys) {
            groups
                .entry(key.clone())
                .or_insert_with(|| (Money::zero(currency), std::collections::BTreeSet::new()));
        }
    }

    /// One row's part, unconverted, or `None` when the grouping cannot
    /// hold it.
    fn row_money(&self, key: Option<&String>) -> Option<Money> {
        let by_key = self.by_key.as_ref()?;
        Some(
            by_key
                .get(&key.cloned())
                .copied()
                .unwrap_or_else(|| Money::zero(self.total.currency())),
        )
    }

    /// One row's seat fees as the report shows them.
    fn row(&self, setup: &Setup, key: Option<&String>) -> Result<Option<String>, ApiError> {
        let Some(by_key) = &self.by_key else {
            return Ok(None);
        };
        let fee = by_key
            .get(&key.cloned())
            .copied()
            .unwrap_or_else(|| Money::zero(setup.fold.currency()));
        Ok(Some(if setup.share {
            share_text(fee.nanos(), self.total.nanos())
        } else {
            setup.money(fee)?
        }))
    }
}

/// The messages not priced yet and their tokens added up by kind.
fn not_priced_yet(cost: &tokencontroller_core::Cost) -> NotPricedYet {
    let mut tokens: BTreeMap<String, u64> = BTreeMap::new();
    for counts in cost.not_priced.values() {
        for (kind, count) in counts.iter() {
            let sum = tokens.entry(kind.to_string()).or_default();
            *sum = sum.saturating_add(count);
        }
    }
    NotPricedYet {
        messages: cost.not_priced.len(),
        tokens,
    }
}

/// Plan, cost and deviation per value of the grouping, with labels from
/// the classifier where one is set up. Groupings other than a tag or
/// attribute name or `person` have no plan.
#[utoipa::path(
    get,
    path = "/reports/deviation",
    tag = "reports",
    params(ReportQuery),
    responses(
        (status = OK, description = "The report, as JSON or CSV", content((DeviationReport = "application/json"), (String = "text/csv"))),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
    ),
)]
async fn deviation_report(
    State(state): State<AppState>,
    member: Member,
    Query(query): Query<ReportQuery>,
) -> Result<Response, ApiError> {
    let setup = Setup::new(&state, &member, &query).await?;
    setup.tags_only("deviation")?;
    let approved = query.approved == Some(true);
    let classifier = crate::plans::Classifier::from_config(&state.config);
    // The cost of each row is the cost of its own lines, the same
    // partition the cost report uses: the row without a value holds the
    // lines that have none, not the whole filter.
    let costs = setup.costs_by_key(approved)?;
    let mut rows = Vec::new();
    for key in setup.keys(approved) {
        let filter = setup.row_filter(key.as_deref())?;
        let cost = costs
            .get(&key)
            .copied()
            .unwrap_or_else(|| Money::zero(setup.fold.currency()));
        // Lines without a value of the grouping have no plan of their own.
        let deviation = if setup.grouping.is_some() && key.is_none() {
            None
        } else {
            setup
                .fold
                .deviation(&filter, setup.window)
                .map_err(|error| ApiError::Internal(error.into()))?
        };
        let mut row = DeviationRow {
            key: key.clone(),
            filter: json::tags_map(&filter.0),
            plan: None,
            cost: setup.money(cost)?,
            deviation: None,
            favourable: None,
            label: None,
        };
        if let Some(deviation) = deviation {
            row.plan = Some(setup.money(deviation.plan)?);
            row.deviation = Some(setup.money(deviation.delta)?);
            row.favourable = Some(deviation.is_favourable());
            if let (Some(classifier), Some(accepted)) =
                (&classifier, setup.fold.accepted(&filter.0))
                && !deviation.delta.is_zero()
            {
                match classifier
                    .label_deviation(
                        &accepted.value,
                        &json::money(cost),
                        &json::money(deviation.delta),
                    )
                    .await
                {
                    Ok(label) => row.label = Some(label.as_str().to_owned()),
                    Err(error) => tracing::warn!("deviation label: {error}"),
                }
            }
        }
        rows.push(row);
    }
    let report = DeviationReport {
        as_of: setup.as_of,
        from: setup.window.from,
        to: setup.window.to,
        filter: json::tags_map(&setup.filter.0),
        by: setup.grouping.as_ref().map(Grouping::word),
        currency: setup.currency.code(),
        missing_rate: setup.missing_rate.clone(),
        rows,
    };
    table(
        &report.rows,
        &[
            ("key", "/key"),
            ("plan", "/plan"),
            ("cost", "/cost"),
            ("deviation", "/deviation"),
            ("favourable", "/favourable"),
            ("label", "/label"),
        ],
        &report,
        query.format.as_deref(),
        "deviation.csv",
    )
}

/// The past windows a forecast averages: three of the next range's length,
/// ending the day before it.
fn past_windows(next: DateRange) -> Vec<DateRange> {
    let days = i64::try_from(next.days()).unwrap_or(i64::MAX);
    let mut windows = Vec::new();
    let mut to = next.from.previous_day();
    for _ in 0..FORECAST_WINDOWS {
        let Some(end) = to else {
            break;
        };
        let Some(start) = end.checked_sub(time::Duration::days(days.saturating_sub(1))) else {
            break;
        };
        if let Ok(window) = DateRange::new(start, end) {
            windows.push(window);
        }
        to = start.previous_day();
    }
    windows.reverse();
    windows
}

/// The cost of the lines the caller may view in each past window, per
/// value of the grouping (`None` for all of them without one).
fn past_costs(
    setup: &Setup,
    past: &[DateRange],
    approved: bool,
) -> Result<Vec<BTreeMap<Option<String>, Money>>, ApiError> {
    let agents = agents(&setup.fold);
    let mut costs = Vec::with_capacity(past.len());
    for window in past {
        let mut by_key: BTreeMap<Option<String>, Money> = BTreeMap::new();
        for line in visible(&setup.fold, &setup.person, &setup.filter, *window, approved) {
            let key = setup
                .grouping
                .as_ref()
                .and_then(|grouping| key_of(line, grouping, &agents));
            let amount = by_key
                .entry(key)
                .or_insert_with(|| Money::zero(setup.fold.currency()));
            *amount = amount
                .checked_add(line.amount)
                .map_err(|error| ApiError::Internal(error.into()))?;
        }
        costs.push(by_key);
    }
    Ok(costs)
}

/// The forecast of the filter for the next range: `from` and `to` name the
/// range ahead; the cost per day over the three ranges of that length
/// before it, times its days.
#[utoipa::path(
    get,
    path = "/reports/forecast",
    tag = "reports",
    params(ReportQuery),
    responses(
        (status = OK, description = "The report, as JSON or CSV", content((ForecastReport = "application/json"), (String = "text/csv"))),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
    ),
)]
async fn forecast_report(
    State(state): State<AppState>,
    member: Member,
    Query(query): Query<ReportQuery>,
) -> Result<Response, ApiError> {
    let setup = Setup::new(&state, &member, &query).await?;
    setup.tags_only("forecast")?;
    let approved = query.approved == Some(true);
    let past = past_windows(setup.window);
    // Every past cost is of the lines the caller may view, per value of
    // the grouping, so the forecast never reaches past what they may see.
    let costs = past_costs(&setup, &past, approved)?;
    // The keys come from the past windows: the values that had cost.
    let keys = if setup.grouping.is_none() {
        vec![None]
    } else {
        let mut keys: Vec<Option<String>> = costs
            .iter()
            .flat_map(|window| window.keys().cloned())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    };
    let zero = Money::zero(setup.fold.currency());
    let days = past.iter().map(|window| window.days()).sum::<u64>();
    let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let mut rows = Vec::new();
    for key in keys {
        let filter = setup.row_filter(key.as_deref())?;
        let mut windows = Vec::with_capacity(past.len());
        let mut total = zero;
        for (window, window_costs) in past.iter().zip(&costs) {
            let cost = window_costs.get(&key).copied().unwrap_or(zero);
            total = total.checked_add(cost).map_err(internal)?;
            windows.push(PastWindow {
                from: window.from,
                to: window.to,
                cost: setup.money(cost)?,
            });
        }
        let forecast = if days == 0 {
            total
        } else {
            total
                .checked_mul_ratio(setup.window.days(), days)
                .map_err(internal)?
        };
        rows.push(ForecastRow {
            key,
            filter: json::tags_map(&filter.0),
            forecast: setup.money(forecast)?,
            past: windows,
        });
    }
    let report = ForecastReport {
        as_of: setup.as_of,
        from: setup.window.from,
        to: setup.window.to,
        filter: json::tags_map(&setup.filter.0),
        by: setup.grouping.as_ref().map(Grouping::word),
        currency: setup.currency.code(),
        missing_rate: setup.missing_rate.clone(),
        rows,
    };
    table(
        &report.rows,
        &[("key", "/key"), ("forecast", "/forecast")],
        &report,
        query.format.as_deref(),
        "forecast.csv",
    )
}

/// The report as JSON, or its rows as a CSV file.
fn table<R: Serialize, T: Serialize>(
    rows: &[R],
    columns: &[csv::Column],
    report: &T,
    format: Option<&str>,
    filename: &str,
) -> Result<Response, ApiError> {
    if csv::wants_csv(format) {
        csv::table(rows, columns, true, filename)
    } else {
        Ok(axum::response::IntoResponse::into_response(Json(report)))
    }
}

/// The saved reports of the organization that are not reversed.
async fn saved(state: &AppState, organization_id: Uuid) -> Result<Vec<SavedReport>, ApiError> {
    let rows = sqlx::query!(
        "SELECT r.id, r.name, r.filter, r.grouped_by, r.from_day, r.to_day, p.email, r.created_at
         FROM saved_reports r JOIN people p ON p.id = r.created_by
         WHERE r.organization_id = $1 AND r.reversed_at IS NULL
         ORDER BY r.created_at, r.id",
        organization_id
    )
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SavedReport {
            id: row.id,
            name: row.name,
            filter: serde_json::from_value(row.filter).unwrap_or_default(),
            by: row.grouped_by,
            from: row.from_day,
            to: row.to_day,
            created_by: row.email,
            created_at: row.created_at,
        })
        .collect())
}

/// The saved reports of the organization.
#[utoipa::path(
    get,
    path = "/reports/saved",
    tag = "reports",
    responses((status = OK, body = Vec<SavedReport>)),
)]
async fn list_saved(
    State(state): State<AppState>,
    member: Member,
) -> Result<Json<Vec<SavedReport>>, ApiError> {
    Ok(Json(saved(&state, member.organization_id).await?))
}

/// Save a filter, grouping and range as a report. Reverse it through
/// `POST /reversals` with its id.
#[utoipa::path(
    post,
    path = "/reports/saved",
    tag = "reports",
    request_body = NewSavedReport,
    responses(
        (status = CREATED, body = SavedReport),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
    ),
)]
async fn save_report(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<NewSavedReport>,
) -> Result<(StatusCode, Json<SavedReport>), ApiError> {
    caller.require_credential(&[CredentialKind::Session, CredentialKind::Service])?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "a saved report needs a name of up to 100 characters".to_owned(),
        ));
    }
    let filter = json::tags(&body.filter)?;
    crate::tags::check_names(&state.db, caller.organization_id, &filter).await?;
    let by = Grouping::parse(body.by.as_deref())?.map(|grouping| grouping.word());
    let from = crate::dates::parse_optional(body.from.as_deref())?;
    let to = crate::dates::parse_optional(body.to.as_deref())?;
    if let (Some(from), Some(to)) = (from, to) {
        crate::dates::range_of(from, to)?;
    }
    let id = events::new_id(prefix::SAVED_REPORT);
    sqlx::query!(
        "INSERT INTO saved_reports (id, organization_id, name, filter, grouped_by, from_day, to_day, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id,
        caller.organization_id,
        name,
        serde_json::to_value(json::tags_map(&filter)).unwrap_or_default(),
        by,
        from,
        to,
        caller.person_id,
    )
    .execute(&state.db)
    .await?;
    let report = saved(&state, caller.organization_id)
        .await?
        .into_iter()
        .find(|report| report.id == id)
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(report)))
}

/// Reverses a saved report: the one who saved it or an org manager.
///
/// # Errors
///
/// [`ApiError::NotFound`] for an id that is not a saved report of the
/// organization, [`ApiError::Conflict`] when it is reversed already,
/// [`ApiError::Forbidden`] for anyone else.
pub async fn reverse_saved(
    state: &AppState,
    caller: &Caller,
    fold: &Fold,
    id: &str,
) -> Result<(), ApiError> {
    let row = sqlx::query!(
        "SELECT created_by, reversed_at FROM saved_reports WHERE organization_id = $1 AND id = $2",
        caller.organization_id,
        id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    if row.reversed_at.is_some() {
        return Err(ApiError::Conflict(
            "the saved report is reversed already".to_owned(),
        ));
    }
    if row.created_by != caller.person_id && !access::is_org_manager(fold, &caller.person()?) {
        return Err(ApiError::Forbidden);
    }
    sqlx::query!(
        "UPDATE saved_reports SET reversed_at = now() WHERE organization_id = $1 AND id = $2",
        caller.organization_id,
        id
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn groupings_are_read_from_the_by_parameter() {
        assert_eq!(Grouping::parse(None).unwrap(), None);
        assert_eq!(Grouping::parse(Some(" ")).unwrap(), None);
        assert_eq!(
            Grouping::parse(Some("person")).unwrap(),
            Some(Grouping::Person)
        );
        assert_eq!(Grouping::parse(Some("day")).unwrap(), Some(Grouping::Day));
        assert_eq!(
            Grouping::parse(Some("project")).unwrap(),
            Some(Grouping::Tag(TagName::project()))
        );
        assert_eq!(
            Grouping::parse(Some("project")).unwrap().unwrap().word(),
            "project"
        );
        assert!(Grouping::parse(Some("not a name!")).is_err());
    }

    #[test]
    fn the_forecast_averages_three_windows_of_the_same_length() {
        let next = DateRange::new(date!(2026 - 04 - 01), date!(2026 - 04 - 10)).unwrap();
        let past = past_windows(next);
        assert_eq!(past.len(), 3);
        assert_eq!(past[2].to, date!(2026 - 03 - 31));
        assert_eq!(past[2].from, date!(2026 - 03 - 22));
        assert_eq!(past[0].from, date!(2026 - 03 - 02));
        assert!(past.iter().all(|window| window.days() == 10));
    }

    #[test]
    fn a_missing_rate_keeps_the_report_in_dollars_with_a_note() {
        let eur = Currency::new("EUR").unwrap();
        let missing = crate::bills::rates::RateError::Missing {
            from: Currency::USD,
            to: eur,
            day: date!(2026 - 12 - 16),
        };
        let (currency, rate, note) = currency_and_rate(Currency::USD, eur, Err(missing));
        assert_eq!(currency, Currency::USD);
        assert_eq!(
            rate,
            tokencontroller_core::ExchangeRate::identity(Currency::USD)
        );
        let note = note.unwrap();
        assert!(note.contains("from USD to EUR for 2026-12-16"), "{note}");
        assert!(note.contains("amounts are in USD"), "{note}");

        let known = tokencontroller_core::ExchangeRate::new(Currency::USD, eur, "0.9").unwrap();
        let (currency, rate, note) = currency_and_rate(Currency::USD, eur, Ok(known));
        assert_eq!((currency, rate, note), (eur, known, None));
    }

    #[test]
    fn shares_are_fractions_of_the_total() {
        assert_eq!(share_text(700, 950), "0.736842");
        assert_eq!(share_text(0, 0), "0");
        assert_eq!(share_text(1, 1), "1");
    }
}
