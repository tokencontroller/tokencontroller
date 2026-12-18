//! The price table (docs: Account > Price table, Reference > Price tables,
//! ADR 0024, ADR 0029): the only cost basis. Managed rows are built in
//! (`LiteLLM`'s price list with our own rows on top, `prices/` at the repo
//! root), come from the file `TC_PRICE_TABLE` names and from the build's
//! hooks; an organization's own rows and overrides are events in its log,
//! and win over managed rows.
//!
//! Owner: the service platform work. Keep this area's code, routes and
//! queries in this folder, and its migrations in `migrations/` named
//! `<timestamp>_price_table_<what>.sql`.

use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use tokencontroller_core::state::State as Fold;
use tokencontroller_core::{Currency, Money, PriceRow, PriceSource, Record, TokenKind};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::error::ApiError;
use crate::events::json::{self, Amount};
use crate::events::{self, Log, access};
use crate::sign_in::Member;

/// The job that reads the price table file again.
pub const JOB: &str = "price-table";
/// How often the file is read again.
pub const JOB_EVERY: Duration = Duration::from_mins(15);

/// This area's routes, relative to `/api/v1`.
#[must_use]
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_price_table))
        .routes(routes!(add_row))
        .routes(routes!(price_as_model))
}

/// One row as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PriceRowView {
    /// The row's event id. An organization's row is reversed by it;
    /// managed rows cannot be reversed.
    pub id: String,
    pub provider: String,
    pub model: String,
    /// The token kind the price is for, such as `input`, `cache_read` or
    /// `cache_write_1h`. Kinds are open names (ADR 0028).
    #[schema(value_type = String, example = "input")]
    pub kind: TokenKind,
    /// US dollars per million tokens, as a decimal string.
    pub price_per_million: String,
    #[serde(with = "crate::dates::day")]
    #[schema(value_type = String, format = Date)]
    pub valid_from: Date,
    /// `managed`, `imported` (from Claude Code's managed settings) or
    /// `organization` (entered by hand).
    #[schema(value_type = String, example = "organization")]
    pub source: PriceSource,
    /// The contract whose own price this is: it wins over every other row,
    /// for that contract's messages only. `null` for the table's own rows.
    pub contract: Option<String>,
    /// The attribute value a message's person must hold for the row to
    /// count, as `name: value`, such as `team: platform`. `null` for
    /// everyone.
    pub attribute: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub recorded_at: OffsetDateTime,
}

impl PriceRowView {
    fn of(event: &tokencontroller_core::Event, row: &PriceRow) -> Self {
        Self {
            id: event.id.to_string(),
            provider: row.provider.clone(),
            model: row.model.clone(),
            kind: row.kind.clone(),
            price_per_million: json::money_exact(row.per_million),
            valid_from: row.valid_from,
            source: row.source,
            contract: row.contract.as_ref().map(ToString::to_string),
            attribute: row
                .attribute
                .as_ref()
                .map(|attribute| format!("{}: {}", attribute.name, attribute.key)),
            recorded_at: event.recorded_at,
        }
    }
}

/// The table as of a moment.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PriceTableView {
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub as_of: OffsetDateTime,
    pub rows: Vec<PriceRowView>,
}

/// A new row of the organization's own.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewPriceRow {
    pub provider: String,
    pub model: String,
    #[schema(value_type = String, example = "input")]
    pub kind: TokenKind,
    /// US dollars per million tokens, as a number or a decimal string.
    #[schema(value_type = String, example = "15.00")]
    pub price_per_million: Amount,
    /// `YYYY-MM-DD`.
    pub valid_from: String,
    /// A contract's own price: the row counts for that contract's messages
    /// only, and wins over the table there. The provider must be the
    /// contract's.
    #[serde(default)]
    pub contract: Option<String>,
}

/// A name a cloud gives a model, such as a Bedrock application inference
/// profile ARN or an Azure deployment name, to price as a model the table
/// has.
#[derive(Debug, Deserialize, ToSchema)]
pub struct PriceAsModel {
    pub provider: String,
    /// The name messages arrive with, such as
    /// `arn:aws:bedrock:eu-central-1:111122223333:application-inference-profile/kd7shop`.
    pub model: String,
    /// The model whose prices it takes, such as
    /// `eu.anthropic.claude-sonnet-4-5-20250929-v1:0`, under the same
    /// provider.
    pub same_as: String,
}

/// What a list is cut by.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PriceTableQuery {
    /// The date up to which the log is read. Default today.
    pub as_of: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

/// The rows in force as of the fold, each with its event.
#[must_use]
pub fn rows_view(log: &Log, fold: &Fold) -> Vec<PriceRowView> {
    let mut views: Vec<PriceRowView> = log
        .events
        .iter()
        .filter(|event| event.recorded_at <= fold.as_of())
        .filter_map(|event| match &event.record {
            Record::PriceRow(row) if fold.prices().contains(row) => {
                Some(PriceRowView::of(event, row))
            }
            _ => None,
        })
        .collect();
    views.sort_by(|a, b| {
        a.provider
            .cmp(&b.provider)
            .then(a.model.cmp(&b.model))
            .then(a.valid_from.cmp(&b.valid_from))
            .then(a.kind.cmp(&b.kind))
    });
    views
}

/// The rows in force: the managed table with your own rows and overrides.
#[utoipa::path(
    get,
    path = "/price-table",
    tag = "price table",
    params(PriceTableQuery),
    responses((status = OK, body = PriceTableView)),
)]
async fn get_price_table(
    State(state): State<AppState>,
    member: Member,
    Query(query): Query<PriceTableQuery>,
) -> Result<Json<PriceTableView>, ApiError> {
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(crate::dates::as_of(query.as_of.as_deref())?)?;
    let rows = rows_view(&log, &fold)
        .into_iter()
        .filter(|row| {
            query
                .provider
                .as_deref()
                .is_none_or(|provider| provider == row.provider)
        })
        .filter(|row| {
            query
                .model
                .as_deref()
                .is_none_or(|model| model == row.model)
        })
        .collect();
    Ok(Json(PriceTableView {
        as_of: fold.as_of(),
        rows,
    }))
}

/// Reads a price per million tokens.
///
/// # Errors
///
/// [`ApiError::BadRequest`] for a negative or unreadable price.
pub fn price(amount: &Amount) -> Result<Money, ApiError> {
    let price = amount.money(Currency::USD)?;
    if price.nanos().is_negative() {
        return Err(ApiError::BadRequest("a price is not negative".to_owned()));
    }
    Ok(price)
}

/// Add a row of your own, for a model the managed table lacks or a price
/// you negotiated: the same provider, model, kind and valid-from date as a
/// managed row overrides it. Org managers only. A wrong row is reversed,
/// never edited.
#[utoipa::path(
    post,
    path = "/price-table/rows",
    tag = "price table",
    request_body = NewPriceRow,
    responses(
        (status = CREATED, body = PriceRowView),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
        (status = CONFLICT, description = "The same row is already in force", body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
async fn add_row(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<NewPriceRow>,
) -> Result<(StatusCode, Json<PriceRowView>), ApiError> {
    member.require_session()?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let person = member.person()?;
    access::require_org_manager(&fold, &person)?;
    let provider = request.provider.trim().to_lowercase();
    if !crate::ingest::provider::PROVIDERS.contains(&provider.as_str()) {
        return Err(ApiError::BadRequest(format!(
            "provider {provider:?} is not one of {}",
            crate::ingest::provider::PROVIDERS.join(", ")
        )));
    }
    let model = request.model.trim();
    if model.is_empty() || model.chars().count() > 200 {
        return Err(ApiError::BadRequest(
            "model has 1 to 200 characters".to_owned(),
        ));
    }
    let contract = match request
        .contract
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(key) => {
            let key = json::tag_value("contract", key)?;
            let Some(terms) = fold.contracts().get(&key) else {
                return Err(ApiError::BadRequest(format!(
                    "contract: {key} is not a contract on record; add it first"
                )));
            };
            if terms.provider != provider {
                return Err(ApiError::BadRequest(format!(
                    "contract {key} is with {}, not {provider}",
                    terms.provider
                )));
            }
            Some(key)
        }
        None => None,
    };
    let row = PriceRow {
        provider,
        model: model.to_owned(),
        kind: request.kind,
        per_million: price(&request.price_per_million)?,
        valid_from: crate::dates::parse(&request.valid_from)?,
        source: PriceSource::Organization,
        contract,
        attribute: None,
    };
    if fold.prices().contains(&row) {
        return Err(ApiError::Conflict(
            "the same row is already in force".to_owned(),
        ));
    }
    let event = events::event(Record::PriceRow(row.clone()))?.by(person);
    events::write(&state, &log, std::slice::from_ref(&event)).await?;
    crate::organizations::record_audit_event(
        &state,
        member.organization_id,
        Some(member.person_id),
        "price_row.added",
        None,
    );
    Ok((StatusCode::CREATED, Json(PriceRowView::of(&event, &row))))
}

/// Price a name a cloud gives a model, such as a Bedrock application
/// inference profile ARN or an Azure deployment name, as a model the table
/// has: adds rows of your own for the name with every price that model has
/// had, each token kind from its own valid-from date. The rows are ordinary
/// rows of your own: a later price change of the model does not move them,
/// and a wrong one is reversed. Org managers only.
#[utoipa::path(
    post,
    path = "/price-table/same-as",
    tag = "price table",
    request_body = PriceAsModel,
    responses(
        (status = CREATED, body = Vec<PriceRowView>),
        (status = BAD_REQUEST, body = crate::error::ErrorBody),
        (status = CONFLICT, description = "The name already has these prices", body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
async fn price_as_model(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<PriceAsModel>,
) -> Result<(StatusCode, Json<Vec<PriceRowView>>), ApiError> {
    member.require_session()?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let person = member.person()?;
    access::require_org_manager(&fold, &person)?;
    let provider = request.provider.trim().to_lowercase();
    let rows = same_as_rows(
        fold.prices(),
        &provider,
        request.model.trim(),
        request.same_as.trim(),
    )?;
    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        events.push(events::event(Record::PriceRow(row.clone()))?.by(person.clone()));
    }
    events::write(&state, &log, &events).await?;
    crate::organizations::record_audit_event(
        &state,
        member.organization_id,
        Some(member.person_id),
        "price_row.added",
        None,
    );
    let views = events
        .iter()
        .zip(&rows)
        .map(|(event, row)| PriceRowView::of(event, row))
        .collect();
    Ok((StatusCode::CREATED, Json(views)))
}

/// What a row name has in front of `same_as` when it is one of
/// `same_as`'s own rows: nothing for the model itself, else a long prompt
/// prefix (`above_100k/`), then up to a tier and a region (`batch/`,
/// `eu/`, `us-east-1/`), each a word of lower case letters, digits, `_`
/// and `-`. `None` for any other name, such as another model's.
fn same_as_prefix(name: &str, same_as: &str) -> Option<String> {
    let under = tokencontroller_core::long_prompt_name(name).map_or(name, |(_, under)| under);
    let rest = under.strip_suffix(same_as)?;
    if !rest.is_empty() {
        let segments = rest.strip_suffix('/')?;
        let words: Vec<&str> = segments.split('/').collect();
        let plain = |word: &str| {
            !word.is_empty()
                && word.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'
                        || byte == b'-'
                })
        };
        if words.len() > 2 || !words.iter().all(|word| plain(word)) {
            return None;
        }
    }
    name.strip_suffix(same_as).map(str::to_owned)
}

/// The organization's rows that price `model` as `same_as`: one for each
/// token kind and valid-from date `same_as` has a row of its own for, at
/// the price that counts on that day for every contract, and the same for
/// its long prompt, regional and tier rows (`above_100k/<same_as>`,
/// `eu/<same_as>`, `batch/<same_as>`). Rows already in force are left out.
///
/// # Errors
///
/// [`ApiError::BadRequest`] for an unknown provider, a name that is empty,
/// too long or the same as the model, or a model with no prices;
/// [`ApiError::Conflict`] when every row is already in force.
pub fn same_as_rows(
    table: &tokencontroller_core::PriceTable,
    provider: &str,
    model: &str,
    same_as: &str,
) -> Result<Vec<PriceRow>, ApiError> {
    if !crate::ingest::provider::PROVIDERS.contains(&provider) {
        return Err(ApiError::BadRequest(format!(
            "provider {provider:?} is not one of {}",
            crate::ingest::provider::PROVIDERS.join(", ")
        )));
    }
    for (field, name) in [("model", model), ("same_as", same_as)] {
        if name.is_empty() || name.chars().count() > 200 {
            return Err(ApiError::BadRequest(format!(
                "{field} has 1 to 200 characters"
            )));
        }
    }
    if model == same_as {
        return Err(ApiError::BadRequest(
            "model and same_as are the same name".to_owned(),
        ));
    }
    // The model's own rows, its long prompt rows (`above_100k/<model>`,
    // ADR 0037), its regional and tier rows (`eu/<model>`,
    // `regional/<model>`, `batch/us/<model>`, ADR 0032) and their long
    // prompt rows, each copied under the same prefix in front of the name.
    let prefix_of = |name: &str| same_as_prefix(name, same_as);
    let days: std::collections::BTreeSet<(String, &TokenKind, Date)> = table
        .rows()
        .filter(|row| row.provider == provider && row.contract.is_none() && row.attribute.is_none())
        .filter_map(|row| Some((prefix_of(&row.model)?, &row.kind, row.valid_from)))
        .collect();
    let rows: Vec<PriceRow> = days
        .into_iter()
        .filter_map(|(prefix, kind, valid_from)| {
            let per_million = table.price(
                provider,
                &format!("{prefix}{same_as}"),
                kind,
                valid_from,
                None,
            )?;
            Some(PriceRow {
                provider: provider.to_owned(),
                model: format!("{prefix}{model}"),
                kind: kind.clone(),
                per_million,
                valid_from,
                source: PriceSource::Organization,
                contract: None,
                attribute: None,
            })
        })
        .collect();
    if rows.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "{provider}/{same_as} has no prices; pick a model the price table has"
        )));
    }
    let new: Vec<PriceRow> = rows
        .into_iter()
        .filter(|row| !table.contains(row))
        .collect();
    if new.is_empty() {
        return Err(ApiError::Conflict(format!(
            "{model} already has the prices of {same_as}"
        )));
    }
    Ok(new)
}

/// Why the price table file cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("line {line}: {problem}")]
    Row { line: u64, problem: String },
    #[error("the file needs the columns provider, model, kind, price_per_million and valid_from")]
    Header,
    #[error("the file cannot be read as CSV: {0}")]
    Unreadable(String),
}

/// Reads the rows of a price table file: `provider,model,kind,
/// price_per_million,valid_from`.
///
/// # Errors
///
/// [`FileError`] naming the first row that is wrong.
pub fn parse_file(text: &str) -> Result<Vec<PriceRow>, FileError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = reader
        .headers()
        .map_err(|error| FileError::Unreadable(error.to_string()))?
        .iter()
        .map(str::to_owned)
        .collect();
    let column = |name: &str| headers.iter().position(|header| header == name);
    let (Some(provider), Some(model), Some(kind), Some(price), Some(valid_from)) = (
        column("provider"),
        column("model"),
        column("kind"),
        column("price_per_million"),
        column("valid_from"),
    ) else {
        return Err(FileError::Header);
    };
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|error| FileError::Unreadable(error.to_string()))?;
        let line = record.position().map_or(0, csv::Position::line);
        let cell = |index: usize| record.get(index).unwrap_or_default().trim().to_owned();
        if record.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let problem = |problem: String| FileError::Row { line, problem };
        let kind_text = cell(kind);
        let kind: TokenKind = serde_json::from_value(serde_json::Value::String(kind_text.clone()))
            .map_err(|_| {
                problem(format!(
                    "{kind_text:?} is not a token kind such as input, output, cache_read, cache_write or cache_write_1h"
                ))
            })?;
        let price_text = cell(price);
        let per_million = Money::parse(&price_text, Currency::USD)
            .map_err(|_| problem(format!("{price_text:?} is not a price")))?;
        if per_million.nanos().is_negative() {
            return Err(problem("a price is not negative".to_owned()));
        }
        let date_text = cell(valid_from);
        let valid_from = crate::dates::parse(&date_text)
            .map_err(|_| problem(format!("{date_text:?} is not a date such as 2026-01-01")))?;
        let provider = cell(provider).to_lowercase();
        let model = cell(model);
        if provider.is_empty() || model.is_empty() {
            return Err(problem("provider and model must not be empty".to_owned()));
        }
        rows.push(PriceRow {
            provider,
            model,
            kind,
            per_million,
            valid_from,
            source: PriceSource::Managed,
            contract: None,
            attribute: None,
        });
    }
    Ok(rows)
}

/// `LiteLLM`'s price list as `scripts/prices/update.py` maps it (ADR 0029).
const LITELLM: &str = include_str!("../../../../prices/litellm.csv");
/// The `LiteLLM` commit `LITELLM` was read from.
pub const LITELLM_COMMIT: &str = include_str!("../../../../prices/litellm-commit");
/// Our own rows: for their provider, model and kind they replace `LiteLLM`'s.
const OVERRIDES: &str = include_str!("../../../../prices/overrides.csv");

/// The built-in rows: `LiteLLM`'s list, where our own rows replace `LiteLLM`'s
/// rows of the same provider, model and kind on every day.
///
/// # Errors
///
/// [`FileError`] if a built-in file is wrong; a test keeps them right.
pub fn built_in() -> Result<Vec<PriceRow>, FileError> {
    let ours = parse_file(OVERRIDES)?;
    let replaced: std::collections::BTreeSet<(&str, &str, &TokenKind)> = ours
        .iter()
        .map(|row| (row.provider.as_str(), row.model.as_str(), &row.kind))
        .collect();
    let mut rows: Vec<PriceRow> = parse_file(LITELLM)?
        .into_iter()
        .filter(|row| !replaced.contains(&(row.provider.as_str(), row.model.as_str(), &row.kind)))
        .collect();
    rows.extend(ours.iter().cloned());
    Ok(rows)
}

/// Stores the built-in rows, then the rows of the file `TC_PRICE_TABLE`
/// names, if one is set, so the file's row wins where both have the same
/// provider, model, kind and valid-from date. A row seen before keeps its
/// load time; a changed price is a new row only when its valid-from date is
/// new, as the docs say rows are never edited. Returns how many built-in
/// rows and file rows there are.
///
/// # Errors
///
/// Fails when the file cannot be read, so the service refuses to start on
/// a wrong file.
pub async fn load(state: &AppState) -> anyhow::Result<(usize, usize)> {
    let built_in = built_in().map_err(|error| anyhow::anyhow!("built-in prices: {error}"))?;
    store_managed(&state.db, &built_in).await?;
    let Some(path) = state.config.price_table.as_deref() else {
        return Ok((built_in.len(), 0));
    };
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|error| anyhow::anyhow!("TC_PRICE_TABLE {path}: {error}"))?;
    let rows =
        parse_file(&text).map_err(|error| anyhow::anyhow!("TC_PRICE_TABLE {path}: {error}"))?;
    store_managed(&state.db, &rows).await?;
    Ok((built_in.len(), rows.len()))
}

/// Writes managed rows, keeping the rows there are.
///
/// # Errors
///
/// Fails if a query fails.
pub async fn store_managed(db: &sqlx::PgPool, rows: &[PriceRow]) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    for row in rows {
        let kind = serde_json::to_value(&row.kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        sqlx::query!(
            r#"INSERT INTO managed_price_rows (provider, model, kind, per_million_nanos, valid_from)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (provider, model, kind, valid_from) DO UPDATE
               SET per_million_nanos = EXCLUDED.per_million_nanos"#,
            row.provider,
            row.model,
            kind,
            row.per_million.nanos(),
            row.valid_from
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The job: reads the file again, so a changed file is picked up without
/// a restart.
///
/// # Errors
///
/// Whatever reading the file fails with.
pub async fn run_job(state: AppState) -> anyhow::Result<String> {
    let (built_in, file) = load(&state).await?;
    let commit: String = LITELLM_COMMIT.trim().chars().take(12).collect();
    Ok(if state.config.price_table.is_some() {
        format!("{built_in} built-in rows (LiteLLM {commit}), {file} rows in the price table file")
    } else {
        format!("{built_in} built-in rows (LiteLLM {commit}), no price table file")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "provider,model,kind,price_per_million,valid_from\n\
        anthropic,claude-opus-5,input,15.00,2026-01-01\n\
        anthropic,claude-opus-5,output,75.00,2026-01-01\n\
        \n\
        anthropic,claude-opus-5,cache_read,1.50,2026-01-01\n\
        anthropic,claude-opus-5,cache_write,18.75,2026-01-01\n";

    #[test]
    fn the_docs_file_reads_into_four_rows() {
        let rows = parse_file(FILE).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3].kind, TokenKind::CACHE_WRITE);
        assert_eq!(json::money_exact(rows[3].per_million), "18.75");
        assert_eq!(rows[0].source, PriceSource::Managed);
    }

    #[test]
    fn the_built_in_rows_read_and_ours_replace_litellms() {
        let rows = built_in().unwrap();
        assert!(rows.len() > 1000, "{} rows", rows.len());
        assert_eq!(LITELLM_COMMIT.trim().len(), 40);
        for row in &rows {
            assert!(
                crate::ingest::provider::PROVIDERS.contains(&row.provider.as_str()),
                "{} is not one of our providers",
                row.provider
            );
        }
        let ours = parse_file(OVERRIDES).unwrap();
        for own in &ours {
            let same: Vec<&PriceRow> = rows
                .iter()
                .filter(|row| {
                    row.provider == own.provider && row.model == own.model && row.kind == own.kind
                })
                .collect();
            assert_eq!(
                same,
                vec![own],
                "only our row for {}/{}",
                own.provider,
                own.model
            );
        }
        let price = |model: &str, kind: TokenKind| {
            rows.iter()
                .find(|row| row.provider == "anthropic" && row.model == model && row.kind == kind)
                .map(|row| json::money_exact(row.per_million))
        };
        assert_eq!(
            price("claude-sonnet-4-5", TokenKind::INPUT).as_deref(),
            Some("3")
        );
        assert_eq!(
            price("claude-sonnet-4-5", TokenKind::CACHE_WRITE_1H).as_deref(),
            Some("6")
        );
        assert_eq!(
            price("claude-opus-4-1", TokenKind::OUTPUT).as_deref(),
            Some("75")
        );
        // One web search is 0.01 US dollars, so a million are 10,000
        // (ADR 0030), for the side call's model and the one that asked.
        for model in ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-4-1"] {
            assert_eq!(
                price(model, TokenKind::WEB_SEARCH).as_deref(),
                Some("10000"),
                "{model}"
            );
        }
    }

    #[test]
    fn copilot_models_are_priced_at_githubs_own_table() {
        let rows = built_in().unwrap();
        let price = |model: &str, kind: TokenKind| {
            rows.iter()
                .find(|row| row.provider == "github" && row.model == model && row.kind == kind)
                .map(|row| json::money_exact(row.per_million))
        };
        // GitHub's "Models and pricing for GitHub Copilot", per million
        // tokens: input, cached input, output.
        for (model, input, cached, output) in [
            ("claude-sonnet-4", "3", "0.3", "15"),
            ("claude-sonnet-4.6", "3", "0.3", "15"),
            ("gpt-5.3-codex", "1.75", "0.175", "14"),
            ("gpt-6.3-astra", "8", "0.4", "40"),
            ("above_272k/gpt-6.3-astra", "16", "0.8", "60"),
        ] {
            assert_eq!(
                price(model, TokenKind::INPUT).as_deref(),
                Some(input),
                "{model}"
            );
            assert_eq!(
                price(model, TokenKind::CACHE_READ).as_deref(),
                Some(cached),
                "{model}"
            );
            assert_eq!(
                price(model, TokenKind::OUTPUT).as_deref(),
                Some(output),
                "{model}"
            );
        }
    }

    #[test]
    fn regional_prices_keep_the_region_in_front_of_the_model() {
        let rows = built_in().unwrap();
        let price = |provider: &str, model: &str, kind: TokenKind| {
            rows.iter()
                .find(|row| row.provider == provider && row.model == model && row.kind == kind)
                .map(|row| json::money_exact(row.per_million))
        };
        // Azure's EU data zone is 10 percent above the global price.
        assert_eq!(
            price("azure_foundry", "gpt-5.1", TokenKind::INPUT).as_deref(),
            Some("1.25")
        );
        assert_eq!(
            price("azure_foundry", "eu/gpt-5.1", TokenKind::INPUT).as_deref(),
            Some("1.375")
        );
        assert_eq!(
            price("azure_foundry", "us/gpt-5.4", TokenKind::OUTPUT).as_deref(),
            Some("16.5")
        );
        // Vertex's regional endpoints, from LiteLLM's regional multiplier.
        let sonnet = "claude-sonnet-4-5@20250929";
        assert_eq!(
            price("gcp_vertex", sonnet, TokenKind::INPUT).as_deref(),
            Some("3")
        );
        assert_eq!(
            price(
                "gcp_vertex",
                &format!("regional/{sonnet}"),
                TokenKind::INPUT
            )
            .as_deref(),
            Some("3.3")
        );
        assert_eq!(
            price(
                "gcp_vertex",
                &format!("regional/{sonnet}"),
                TokenKind::OUTPUT
            )
            .as_deref(),
            Some("16.5")
        );
        // Bedrock's eu. profile keeps its own price, and in-region rows
        // name their region.
        assert_eq!(
            price(
                "aws_bedrock",
                "eu.anthropic.claude-sonnet-4-5-20250929-v1:0",
                TokenKind::INPUT
            )
            .as_deref(),
            Some("3.3")
        );
        assert_eq!(
            price(
                "aws_bedrock",
                "us-gov-east-1/anthropic.claude-sonnet-4-5-20250929-v1:0",
                TokenKind::INPUT
            )
            .as_deref(),
            Some("3.6")
        );
        // Names with anything else in front are still left out. A service
        // tier may stand in front of the region (ADR 0035).
        // A long prompt's threshold stands in front of both (ADR 0037).
        let tiers = ["batch", "flex", "fast", "ultrafast", "2h", "8h"];
        for row in &rows {
            let name = tokencontroller_core::long_prompt_name(&row.model)
                .map_or(row.model.as_str(), |(_, rest)| rest);
            let name = name
                .split_once('/')
                .filter(|(tier, _)| tiers.contains(tier))
                .map_or(name, |(_, rest)| rest);
            let Some((region, rest)) = name.split_once('/') else {
                continue;
            };
            assert!(!rest.contains('/'), "{}", row.model);
            assert!(
                region == "regional"
                    || region == "eu"
                    || region == "us"
                    || region.split('-').count() >= 3,
                "{}/{}",
                row.provider,
                row.model
            );
        }
    }

    #[test]
    fn a_long_prompt_is_priced_at_the_built_in_long_prompt_rows() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            if row.provider == "anthropic" || row.provider == "google" {
                table.insert(row).unwrap();
            }
        }
        let at = time::macros::datetime!(2026-12-17 10:00 UTC);
        let cost =
            |provider: &str, model: &str, tier: Option<&str>, tokens: &[(TokenKind, u64)]| {
                let counts: tokencontroller_core::TokenCounts = tokens.iter().cloned().collect();
                table
                    .cost_for(
                        Some(&counts),
                        tokencontroller_core::Priced::model(Some(provider), model).in_tier(tier),
                        at,
                        None,
                        &tokencontroller_core::Tags::new(),
                    )
                    .unwrap()
                    .amount
                    .map(json::money_exact)
            };
        let haiku = "claude-haiku-5-5";
        // Anthropic's pricing page: 0.10 and 0.50 per million up to 100,000
        // prompt tokens, 0.50 and 2.50 over it, cache reads counted in.
        assert_eq!(
            cost(
                "anthropic",
                haiku,
                None,
                &[(TokenKind::INPUT, 200_000), (TokenKind::OUTPUT, 20_000)]
            )
            .as_deref(),
            Some("0.15")
        );
        assert_eq!(
            cost(
                "anthropic",
                haiku,
                None,
                &[
                    (TokenKind::INPUT, 20_000),
                    (TokenKind::CACHE_READ, 100_000),
                    (TokenKind::OUTPUT, 10_000)
                ]
            )
            .as_deref(),
            Some("0.04")
        );
        assert_eq!(
            cost(
                "anthropic",
                haiku,
                None,
                &[(TokenKind::INPUT, 100_000), (TokenKind::OUTPUT, 20_000)]
            )
            .as_deref(),
            Some("0.02")
        );
        assert_eq!(
            cost(
                "anthropic",
                haiku,
                Some("batch"),
                &[(TokenKind::INPUT, 200_000), (TokenKind::OUTPUT, 20_000)]
            )
            .as_deref(),
            Some("0.075")
        );
        // Gemini 2.5 Pro doubles its input price over 200,000 tokens.
        assert_eq!(
            cost(
                "google",
                "gemini-2.5-pro",
                None,
                &[(TokenKind::INPUT, 300_000)]
            )
            .as_deref(),
            Some("0.75")
        );
    }

    #[test]
    fn each_cloud_prices_a_long_sonnet_prompt_at_its_own_long_rows() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            table.insert(row).unwrap();
        }
        let at = time::macros::datetime!(2026-03-17 10:00 UTC);
        let cost = |provider: &str, model: &str, region: Option<&str>, input: u64| {
            let counts: tokencontroller_core::TokenCounts =
                [(TokenKind::INPUT, input), (TokenKind::OUTPUT, 100_000)]
                    .into_iter()
                    .collect();
            table
                .cost_for(
                    Some(&counts),
                    tokencontroller_core::Priced::model(Some(provider), model).in_region(region),
                    at,
                    None,
                    &tokencontroller_core::Tags::new(),
                )
                .unwrap()
                .amount
                .map(json::money_exact)
        };
        // Sonnet 4.5's 1M context beta: over 200,000 prompt tokens input
        // costs twice and output 1.5 times, on every route; regional
        // endpoints add 10 percent on top. 1M input and 0.1M output.
        let routes = [
            ("anthropic", "claude-sonnet-4-5", None, "8.25"),
            ("anthropic", "claude-sonnet-4-5-20250929", None, "8.25"),
            ("anthropic", "claude-sonnet-4", None, "8.25"),
            ("azure_foundry", "claude-sonnet-4-5", None, "8.25"),
            (
                "aws_bedrock",
                "global.anthropic.claude-sonnet-4-5-20250929-v1:0",
                None,
                "8.25",
            ),
            (
                "aws_bedrock",
                "eu.anthropic.claude-sonnet-4-5-20250929-v1:0",
                None,
                "9.075",
            ),
            ("gcp_vertex", "claude-sonnet-4-5@20250929", None, "8.25"),
            (
                "gcp_vertex",
                "claude-sonnet-4-5@20250929",
                Some("europe-west1"),
                "9.075",
            ),
        ];
        for (provider, model, region, expected) in routes {
            assert_eq!(
                cost(provider, model, region, 1_000_000).as_deref(),
                Some(expected),
                "{provider} {model} {region:?}"
            );
        }
        // At 200,000 the short rows still hold: 0.60 + 1.50.
        assert_eq!(
            cost("azure_foundry", "claude-sonnet-4-5", None, 200_000).as_deref(),
            Some("2.1")
        );
        // Sonnet 4.6 has the 1M window at its standard price, and Haiku 4.5
        // has no long prompt price.
        assert_eq!(
            cost("anthropic", "claude-sonnet-4-6", None, 1_000_000).as_deref(),
            Some("4.5")
        );
        assert_eq!(
            cost(
                "gcp_vertex",
                "claude-haiku-4-5",
                Some("europe-west1"),
                150_000
            )
            .as_deref(),
            Some("0.715")
        );
        // Haiku 5.5 over 100,000 on each cloud: 0.15 * 0.5 + 0.1 * 2.5.
        for (provider, model, region, expected) in [
            ("anthropic", "claude-haiku-5-5", None, "0.325"),
            ("azure_foundry", "claude-haiku-5-5", None, "0.325"),
            (
                "aws_bedrock",
                "global.anthropic.claude-haiku-5-5",
                None,
                "0.325",
            ),
            ("gcp_vertex", "claude-haiku-5-5", None, "0.325"),
        ] {
            assert_eq!(
                cost(provider, model, region, 150_000).as_deref(),
                Some(expected),
                "{provider} {model}"
            );
        }
    }

    #[test]
    fn openais_completion_windows_are_priced_below_standard() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            if row.provider == "openai" {
                table.insert(row).unwrap();
            }
        }
        let at = time::macros::datetime!(2026-12-17 10:00 UTC);
        let cost = |model: &str, tier: Option<&str>, tokens: &[(TokenKind, u64)]| {
            let counts: tokencontroller_core::TokenCounts = tokens.iter().cloned().collect();
            table
                .cost_for(
                    Some(&counts),
                    tokencontroller_core::Priced::model(Some("openai"), model).in_tier(tier),
                    at,
                    None,
                    &tokencontroller_core::Tags::new(),
                )
                .unwrap()
                .amount
                .map(json::money_exact)
        };
        // OpenAI's pricing page: gpt-6.2-sol is 2.00 and 10.00 per million
        // at Standard; the 2-hour window is 30 percent below, the 8-hour 40.
        let call = [(TokenKind::INPUT, 100_000), (TokenKind::OUTPUT, 10_000)];
        assert_eq!(cost("gpt-6.2-sol", None, &call).as_deref(), Some("0.3"));
        assert_eq!(
            cost("gpt-6.2-sol", Some("2h"), &call).as_deref(),
            Some("0.21")
        );
        assert_eq!(
            cost("gpt-6.2-sol", Some("8h"), &call).as_deref(),
            Some("0.18")
        );
        // Over 272,000 prompt tokens the window takes off the long rates.
        let long = [(TokenKind::INPUT, 300_000), (TokenKind::OUTPUT, 10_000)];
        assert_eq!(
            cost("gpt-6.2-sol", Some("8h"), &long).as_deref(),
            Some("0.81")
        );
        // A model OpenAI names no window for stays not priced yet.
        assert_eq!(cost("gpt-5.4", Some("8h"), &call), None);
    }

    #[test]
    fn a_name_is_priced_as_a_model_with_rows_of_its_own() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            if row.provider == "aws_bedrock" {
                table.insert(row).unwrap();
            }
        }
        let arn = "arn:aws:bedrock:eu-central-1:111122223333:application-inference-profile/kd7shop";
        let profile = "eu.anthropic.claude-sonnet-4-5-20250929-v1:0";
        let rows = same_as_rows(&table, "aws_bedrock", arn, profile).unwrap();
        let kinds: Vec<(String, String)> = rows
            .iter()
            .map(|row| {
                (
                    serde_json::to_value(&row.kind)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    json::money_exact(row.per_million),
                )
            })
            .collect();
        assert!(
            kinds.contains(&("input".to_owned(), "3.3".to_owned())),
            "{kinds:?}"
        );
        assert!(
            kinds.contains(&("output".to_owned(), "16.5".to_owned())),
            "{kinds:?}"
        );
        for row in &rows {
            // Sonnet 4.5 costs more over 200,000 prompt tokens on Bedrock,
            // and may cost more in a region: each row keeps its prefix.
            let prefix = row.model.strip_suffix(arn).unwrap();
            assert!(same_as_prefix(&row.model, arn).is_some(), "{}", row.model);
            assert_eq!(row.source, PriceSource::Organization);
            assert!(table.contains(&PriceRow {
                model: format!("{prefix}{profile}"),
                source: PriceSource::Managed,
                ..row.clone()
            }));
        }
        let before = tokencontroller_core::TokenCounts::new()
            .with(TokenKind::INPUT, 1_000_000)
            .with(TokenKind::OUTPUT, 100_000);
        let at = time::macros::datetime!(2026-11-05 10:00 UTC);
        let cost = |table: &tokencontroller_core::PriceTable| {
            table
                .cost_of(Some(&before), Some("aws_bedrock"), arn, at, None)
                .unwrap()
        };
        assert_eq!(cost(&table).amount, None);
        for row in rows {
            table.insert(row).unwrap();
        }
        // A prompt of a million tokens is over 200,000: the profile's long
        // prompt prices, 6.60 and 24.75 per million, not 3.30 and 16.50.
        assert_eq!(
            cost(&table).amount.map(json::money_exact).as_deref(),
            Some("9.075")
        );
        // Asked again, nothing is new.
        assert!(matches!(
            same_as_rows(&table, "aws_bedrock", arn, profile),
            Err(ApiError::Conflict(_))
        ));
        for (provider, model, same_as) in [
            ("acme", arn, profile),
            ("aws_bedrock", "", profile),
            ("aws_bedrock", arn, arn),
            ("aws_bedrock", arn, "no-such-model"),
        ] {
            assert!(matches!(
                same_as_rows(&table, provider, model, same_as),
                Err(ApiError::BadRequest(_))
            ));
        }
    }

    #[test]
    fn a_name_priced_as_a_model_gets_its_long_prompt_rows_too() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            if row.provider == "aws_bedrock" {
                table.insert(row).unwrap();
            }
        }
        let arn = "arn:aws:bedrock:us-east-1:111122223333:application-inference-profile/summarizer";
        let haiku = "global.anthropic.claude-haiku-5-5";
        let rows = same_as_rows(&table, "aws_bedrock", arn, haiku).unwrap();
        let long = format!("above_100k/{arn}");
        assert!(
            rows.iter().any(|row| row.model == long
                && row.kind == TokenKind::INPUT
                && json::money_exact(row.per_million) == "0.5"),
            "{:?}",
            rows.iter().map(|row| &row.model).collect::<Vec<_>>()
        );
        assert!(rows.iter().all(|row| row.model == arn || row.model == long));
        for row in rows {
            table.insert(row).unwrap();
        }
        let counts = tokencontroller_core::TokenCounts::new()
            .with(TokenKind::INPUT, 200_000)
            .with(TokenKind::OUTPUT, 20_000);
        let at = time::macros::datetime!(2026-12-17 10:00 UTC);
        let cost = table
            .cost_of(Some(&counts), Some("aws_bedrock"), arn, at, None)
            .unwrap();
        assert_eq!(cost.amount.map(json::money_exact).as_deref(), Some("0.15"));
    }

    #[test]
    fn a_name_priced_as_a_model_gets_its_regional_rows_too() {
        let mut table = tokencontroller_core::PriceTable::new(Currency::USD);
        for row in built_in().unwrap() {
            if row.provider == "azure_foundry" {
                table.insert(row).unwrap();
            }
        }
        // An Azure deployment in the EU data zone, named as Azure names it.
        let deployment = "gpt51-ptu";
        let rows = same_as_rows(&table, "azure_foundry", deployment, "gpt-5.1").unwrap();
        let regional = format!("eu/{deployment}");
        assert!(
            rows.iter().any(|row| row.model == regional
                && row.kind == TokenKind::INPUT
                && json::money_exact(row.per_million) == "1.375"),
            "{:?}",
            rows.iter().map(|row| &row.model).collect::<Vec<_>>()
        );
        // Another model's rows, such as gpt-5.1-mini's, stay out.
        assert!(rows.iter().all(|row| row.model.ends_with(deployment)));
        assert_eq!(
            same_as_prefix("eu/gpt-5.1", "gpt-5.1").as_deref(),
            Some("eu/")
        );
        assert!(same_as_prefix("above_200k/batch/us/gpt-5.1", "gpt-5.1").is_some());
        assert!(same_as_prefix("a/b/c/gpt-5.1", "gpt-5.1").is_none());
        assert!(same_as_prefix("eu.x/gpt-5.1", "gpt-5.1").is_none());
        assert!(same_as_prefix("eu/gpt-5.1-mini", "gpt-5.1").is_none());
        for row in rows {
            table.insert(row).unwrap();
        }
        let counts = tokencontroller_core::TokenCounts::new().with(TokenKind::INPUT, 1_000_000);
        let at = time::macros::datetime!(2026-11-05 10:00 UTC);
        let cost = |region: Option<&str>| {
            table
                .cost_for(
                    Some(&counts),
                    tokencontroller_core::price::Priced::model(Some("azure_foundry"), deployment)
                        .in_region(region),
                    at,
                    None,
                    &tokencontroller_core::Tags::new(),
                )
                .unwrap()
                .amount
                .map(json::money_exact)
        };
        // As the model itself costs there: 1.375 in the EU, 10 % above 1.25.
        assert_eq!(cost(Some("eu")).as_deref(), Some("1.375"));
        assert_eq!(cost(None).as_deref(), Some("1.25"));
    }

    #[test]
    fn a_wrong_row_names_its_line() {
        let wrong =
            "provider,model,kind,price_per_million,valid_from\nanthropic,m,Tokens!,1,2026-01-01\n";
        assert!(matches!(
            parse_file(wrong),
            Err(FileError::Row { line: 2, .. })
        ));
        assert_eq!(parse_file("provider,model\n"), Err(FileError::Header));
        let negative =
            "provider,model,kind,price_per_million,valid_from\nanthropic,m,input,-1,2026-01-01\n";
        assert!(parse_file(negative).is_err());
        assert!(price(&Amount::Text("-1".to_owned())).is_err());
        assert_eq!(
            price(&Amount::Text("15".to_owned())).unwrap().nanos(),
            15_000_000_000
        );
    }
}
