//! Price connections: Claude Code's managed settings, read with an Anthropic
//! Admin API key, imported as price rows of one contract (ADR 0031, docs:
//! Account > Price table, "From Claude Code's managed settings").
//!
//! An org manager connects a key under _Price table_, with the contract the
//! Claude Code sessions run under and the attribute name that says who is in
//! which RBAC group, then maps each group to a value of that attribute. The
//! `price-imports` job reads the settings once a day, or at once when
//! someone asks, and writes the rows the contract does not have yet.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Context as _;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;
use tokencontroller_core::{PriceAttribute, Record, TagName, TagValue};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::bills::PullError;
use super::claude_code_prices::{
    self, Clash, DEFAULT_GROUP, ManagedSettings, Mode, ModelPricing, Scope,
};
use super::{ConnectionStatus, secrets};
use crate::AppState;
use crate::error::{ApiError, ErrorBody};
use crate::events::{self, Log, access, json};
use crate::sign_in::{Caller, Member};

/// The job that imports prices.
pub const JOB: &str = "price-imports";

/// How often the job looks for connections that are due.
pub const JOB_EVERY: Duration = Duration::from_mins(15);

/// How often each connection is read, in hours.
const IMPORT_EVERY_HOURS: i32 = 24;

/// Connections one run reads at most.
const PER_RUN: i64 = 20;

/// The one source there is.
const SOURCE: &str = "claude_code_managed_settings";

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_price_connections, add_price_connection))
        .routes(routes!(remove_price_connection))
        .routes(routes!(map_group))
        .routes(routes!(import_now))
}

/// One model's rates in a group's `modelPricing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ModelRatesView {
    pub model: String,
    pub input: String,
    pub output: String,
    pub cache_read: String,
    pub cache_write: String,
}

/// An RBAC group, or the catch-all, with its rates and its attribute value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PriceGroupView {
    /// Anthropic's RBAC group id, or `default` for everyone else.
    pub group_id: String,
    /// `active`, `deleted` or `unknown`. Only active groups import.
    pub status: String,
    /// The multiplier, as a decimal string, when the group sets one.
    pub multiplier: Option<String>,
    pub overrides: Vec<ModelRatesView>,
    /// Whether the group's settings set `modelPricing` at all.
    pub has_pricing: bool,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub settings_updated_at: Option<OffsetDateTime>,
    /// The attribute value whose people get the group's rates. Always
    /// `null` for the catch-all, which counts for everyone else.
    pub attribute_key: Option<String>,
    /// People who hold the value today.
    pub people: usize,
}

/// A connected price source, as the web app shows it. The key is never sent
/// back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PriceConnectionView {
    pub id: Uuid,
    pub key_hint: String,
    /// The contract the imported rows belong to.
    pub contract: String,
    /// The attribute name whose values say who is in which group.
    pub attribute_name: String,
    /// The mode Anthropic reported: in `organization` mode nothing imports,
    /// as the API does not share the organization-wide configuration.
    pub mode: Option<Mode>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_import_at: Option<OffsetDateTime>,
    pub status: ConnectionStatus,
    /// Why the last import failed.
    pub message: Option<String>,
    pub groups: Vec<PriceGroupView>,
    /// Rates the import left alone because a row entered by hand applies.
    pub clashes: Vec<Clash>,
}

/// A price source to connect.
#[derive(Deserialize, ToSchema)]
pub struct NewPriceConnection {
    /// An Admin API key of the Claude Enterprise organization with the scope
    /// `read:claude_code_managed_settings`.
    pub key: String,
    /// The contract Claude Code's sessions run under.
    pub contract: String,
    /// The attribute name whose values say who is in which group, such as
    /// `team`.
    pub attribute_name: String,
}

/// The attribute value for one group.
#[derive(Deserialize, ToSchema)]
pub struct GroupMapping {
    /// A value of the connection's attribute name, or `null` to stop
    /// importing the group.
    pub attribute_key: Option<String>,
}

fn rates_view(pricing: &serde_json::Value) -> (Option<String>, Vec<ModelRatesView>) {
    let read = ModelPricing::read(pricing);
    let overrides = read
        .overrides
        .iter()
        .map(|(model, rates)| ModelRatesView {
            model: model.clone(),
            input: json::money_exact(rates.input),
            output: json::money_exact(rates.output),
            cache_read: json::money_exact(rates.cache_read),
            cache_write: json::money_exact(rates.cache_write),
        })
        .collect();
    (
        read.multiplier
            .map(|multiplier| multiplier.normalize().to_string()),
        overrides,
    )
}

async fn views(
    state: &AppState,
    organization_id: Uuid,
    only: Option<Uuid>,
) -> Result<Vec<PriceConnectionView>, ApiError> {
    let rows = sqlx::query!(
        "SELECT id, key_hint, contract, attribute_name, mode, last_import_at, last_error, clashes
         FROM price_connections
         WHERE organization_id = $1 AND ($2::uuid IS NULL OR id = $2)
         ORDER BY created_at, id",
        organization_id,
        only
    )
    .fetch_all(&state.db)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let log = Log::load(state, organization_id).await?;
    let now = OffsetDateTime::now_utc();
    let fold = log.fold(now)?;
    let mut out = Vec::new();
    for row in rows {
        let groups = sqlx::query!(
            "SELECT group_id, status, model_pricing, settings_updated_at, attribute_key
             FROM price_connection_groups WHERE connection_id = $1
             ORDER BY position, group_id",
            row.id
        )
        .fetch_all(&state.db)
        .await?;
        let name = TagName::new(&row.attribute_name).ok();
        let groups = groups
            .into_iter()
            .map(|group| {
                let (multiplier, overrides) = group
                    .model_pricing
                    .as_ref()
                    .map(rates_view)
                    .unwrap_or_default();
                let people = match (&name, group.attribute_key.as_deref()) {
                    (Some(name), Some(key)) => TagValue::new(key).map_or(0, |key| {
                        fold.values().holders_on(name, &key, now.date()).count()
                    }),
                    _ => 0,
                };
                PriceGroupView {
                    group_id: group.group_id,
                    status: group.status,
                    multiplier,
                    overrides,
                    has_pricing: group.model_pricing.is_some(),
                    settings_updated_at: group.settings_updated_at,
                    attribute_key: group.attribute_key,
                    people,
                }
            })
            .collect();
        out.push(PriceConnectionView {
            id: row.id,
            key_hint: row.key_hint,
            contract: row.contract,
            attribute_name: row.attribute_name,
            mode: row.mode.as_deref().and_then(Mode::from_name),
            last_import_at: row.last_import_at,
            status: ConnectionStatus::of(row.last_error.as_ref()),
            message: row.last_error,
            groups,
            clashes: serde_json::from_value(row.clashes).unwrap_or_default(),
        });
    }
    Ok(out)
}

async fn view(
    state: &AppState,
    organization_id: Uuid,
    id: Uuid,
) -> Result<PriceConnectionView, ApiError> {
    views(state, organization_id, Some(id))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)
}

/// The price sources the organization connected. Org managers only.
#[utoipa::path(
    get,
    path = "/price-connections",
    tag = "integrations",
    responses((status = OK, body = Vec<PriceConnectionView>)),
)]
async fn list_price_connections(
    State(state): State<AppState>,
    member: Member,
) -> Result<Json<Vec<PriceConnectionView>>, ApiError> {
    require_org_manager(&state, &member).await?;
    Ok(Json(views(&state, member.organization_id, None).await?))
}

/// Connect Claude Code's managed settings with an Anthropic Admin API key.
/// Org managers only. The first import starts right away; each RBAC group
/// imports once it has an attribute value.
#[utoipa::path(
    post,
    path = "/price-connections",
    tag = "integrations",
    request_body = NewPriceConnection,
    responses(
        (status = CREATED, body = PriceConnectionView),
        (status = BAD_REQUEST, description = "The key, contract or attribute name is missing or wrong", body = ErrorBody),
        (status = CONFLICT, description = "Claude Code's managed settings are already connected", body = ErrorBody),
    ),
)]
async fn add_price_connection(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<NewPriceConnection>,
) -> Result<(StatusCode, Json<PriceConnectionView>), ApiError> {
    caller.require_session()?;
    let fold = require_org_manager(&state, &caller).await?;
    let key = body.key.trim().to_owned();
    if key.is_empty() {
        return Err(ApiError::BadRequest(
            "Add an Admin API key with the read:claude_code_managed_settings scope.".to_owned(),
        ));
    }
    let contract = json::tag_value("contract", body.contract.trim())?;
    match fold.contracts().get(&contract) {
        None => {
            return Err(ApiError::BadRequest(format!(
                "contract: {contract} is not a contract on record"
            )));
        }
        Some(terms) if terms.provider != "anthropic" => {
            return Err(ApiError::BadRequest(format!(
                "contract {contract} is with {}, not Anthropic",
                terms.provider
            )));
        }
        Some(_) => {}
    }
    let attribute_name = body.attribute_name.trim();
    if crate::tags::kind_of(&state.db, caller.organization_id, attribute_name).await?
        != Some(crate::tags::Kind::Attribute)
    {
        return Err(ApiError::BadRequest(format!(
            "attribute_name: {attribute_name:?} is not an attribute name; add it under Attributes first"
        )));
    }
    let key_hint = secrets::hint(&key);
    let sealed = secrets::seal(&state.config.secret_key, &key).context("could not seal the key")?;
    let id = sqlx::query_scalar!(
        "INSERT INTO price_connections
             (organization_id, source, sealed_key, key_hint, contract, attribute_name,
              created_by, import_requested_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, now())
         ON CONFLICT (organization_id, source) DO NOTHING
         RETURNING id",
        caller.organization_id,
        SOURCE,
        sealed,
        key_hint,
        contract.as_str(),
        attribute_name,
        caller.person_id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| {
        ApiError::Conflict(
            "Claude Code's managed settings are already connected; disconnect them first"
                .to_owned(),
        )
    })?;
    crate::jobs::request_now(&state.db, JOB).await?;
    crate::organizations::record_audit_event(
        &state,
        caller.organization_id,
        Some(caller.person_id),
        "price_connection.added",
        None,
    );
    Ok((
        StatusCode::CREATED,
        Json(view(&state, caller.organization_id, id).await?),
    ))
}

/// Disconnect. Org managers only. Imported rows stay, and stop updating.
#[utoipa::path(
    delete,
    path = "/price-connections/{id}",
    tag = "integrations",
    params(("id" = Uuid, Path, description = "The price connection")),
    responses(
        (status = NO_CONTENT, description = "Disconnected"),
        (status = NOT_FOUND, body = ErrorBody),
    ),
)]
async fn remove_price_connection(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    caller.require_session()?;
    require_org_manager(&state, &caller).await?;
    let deleted = sqlx::query!(
        "DELETE FROM price_connections WHERE organization_id = $1 AND id = $2",
        caller.organization_id,
        id
    )
    .execute(&state.db)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Pick the attribute value whose people get an RBAC group's rates, or
/// `null` to stop importing it. Org managers only. An import starts at once.
#[utoipa::path(
    put,
    path = "/price-connections/{id}/groups/{group_id}",
    tag = "integrations",
    params(
        ("id" = Uuid, Path, description = "The price connection"),
        ("group_id" = String, Path, description = "Anthropic's RBAC group id"),
    ),
    request_body = GroupMapping,
    responses(
        (status = OK, body = PriceConnectionView),
        (status = BAD_REQUEST, body = ErrorBody),
        (status = CONFLICT, description = "Another group already has that value", body = ErrorBody),
        (status = NOT_FOUND, body = ErrorBody),
    ),
)]
async fn map_group(
    State(state): State<AppState>,
    caller: Caller,
    Path((id, group_id)): Path<(Uuid, String)>,
    Json(body): Json<GroupMapping>,
) -> Result<Json<PriceConnectionView>, ApiError> {
    caller.require_session()?;
    let fold = require_org_manager(&state, &caller).await?;
    if group_id == DEFAULT_GROUP {
        return Err(ApiError::BadRequest(
            "everyone else needs no attribute value: its rates count for everyone not in a group"
                .to_owned(),
        ));
    }
    let attribute_name = sqlx::query_scalar!(
        "SELECT attribute_name FROM price_connections WHERE organization_id = $1 AND id = $2",
        caller.organization_id,
        id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let key = match body
        .attribute_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(key) => {
            let key = json::tag_value(&attribute_name, key)?;
            let name = json::tag_name(&attribute_name)?;
            if fold.values().attribute_value(&name, &key).is_none() {
                return Err(ApiError::BadRequest(format!(
                    "{attribute_name}: {key} is not a value on record; add it under Attributes first"
                )));
            }
            Some(key.to_string())
        }
        None => None,
    };
    let updated = sqlx::query!(
        "UPDATE price_connection_groups SET attribute_key = $3
         WHERE connection_id = $1 AND group_id = $2
           AND organization_id = $4",
        id,
        group_id,
        key,
        caller.organization_id
    )
    .execute(&state.db)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.is_unique_violation() => ApiError::Conflict(format!(
            "another group already has {attribute_name}: {}; a value stands for one group",
            key.as_deref().unwrap_or_default()
        )),
        _ => ApiError::from(error),
    })?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    request_import(&state, caller.organization_id, id).await?;
    Ok(Json(view(&state, caller.organization_id, id).await?))
}

/// Read the managed settings now instead of at the next daily import. Org
/// managers only.
#[utoipa::path(
    post,
    path = "/price-connections/{id}/import",
    tag = "integrations",
    params(("id" = Uuid, Path, description = "The price connection")),
    responses(
        (status = ACCEPTED, description = "The import starts within a minute", body = PriceConnectionView),
        (status = NOT_FOUND, body = ErrorBody),
    ),
)]
async fn import_now(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<PriceConnectionView>), ApiError> {
    caller.require_session()?;
    require_org_manager(&state, &caller).await?;
    request_import(&state, caller.organization_id, id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(view(&state, caller.organization_id, id).await?),
    ))
}

async fn request_import(state: &AppState, organization_id: Uuid, id: Uuid) -> Result<(), ApiError> {
    let asked = sqlx::query!(
        "UPDATE price_connections SET import_requested_at = now()
         WHERE organization_id = $1 AND id = $2",
        organization_id,
        id
    )
    .execute(&state.db)
    .await?;
    if asked.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    crate::jobs::request_now(&state.db, JOB).await?;
    Ok(())
}

/// Refuses callers who are not org managers as of now, and gives the fold.
async fn require_org_manager(
    state: &AppState,
    caller: &Caller,
) -> Result<tokencontroller_core::state::State, ApiError> {
    let person = caller.person()?;
    let log = Log::load(state, caller.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    access::require_org_manager(&fold, &person)?;
    Ok(fold)
}

/// Why one connection did not import.
#[derive(Debug, thiserror::Error)]
enum ImportFailure {
    #[error("{0}")]
    Pull(#[from] PullError),
    #[error("{0}")]
    Secret(#[from] secrets::SecretError),
    #[error("{0}")]
    Setup(String),
    #[error("{0}")]
    Database(#[from] sqlx::Error),
    #[error("{0}")]
    Api(#[from] ApiError),
}

impl ImportFailure {
    /// Whether the failure is on the side of Token Controller or Anthropic
    /// as a whole, rather than one organization's key or setup.
    const fn is_outage(&self) -> bool {
        match self {
            Self::Pull(error) => matches!(
                error,
                PullError::Network(_) | PullError::Provider { .. } | PullError::Format(_)
            ),
            Self::Database(_) | Self::Api(_) => true,
            Self::Secret(_) | Self::Setup(_) => false,
        }
    }
}

/// The `price-imports` job, against Anthropic's own address.
///
/// # Errors
///
/// As [`import_due`].
pub async fn run_job(state: AppState) -> anyhow::Result<String> {
    import_due(
        state,
        claude_code_prices::BASE_URL,
        OffsetDateTime::now_utc(),
    )
    .await
}

/// Imports each connection that is due, at most [`PER_RUN`] of them.
///
/// # Errors
///
/// Fails when the database fails, or when every connection it tried failed
/// for a reason that is not one organization's own.
pub async fn import_due(
    state: AppState,
    base_url: &str,
    now: OffsetDateTime,
) -> anyhow::Result<String> {
    let client = super::http::client().context("could not build the HTTP client")?;
    let due = sqlx::query!(
        "UPDATE price_connections SET last_import_started_at = now()
         WHERE id IN (
             SELECT id FROM price_connections
             WHERE last_import_started_at IS NULL
                OR last_import_started_at <= now() - make_interval(hours => $1)
                OR import_requested_at >= last_import_started_at
             ORDER BY last_import_started_at NULLS FIRST
             LIMIT $2)
         RETURNING id, organization_id, sealed_key, contract, attribute_name",
        IMPORT_EVERY_HOURS,
        PER_RUN
    )
    .fetch_all(&state.db)
    .await?;
    let mut imported = 0_usize;
    let mut rows = 0_usize;
    let mut outages = Vec::new();
    for connection in &due {
        let result = import_one(
            &state,
            &client,
            base_url,
            Due {
                id: connection.id,
                organization_id: connection.organization_id,
                sealed_key: &connection.sealed_key,
                contract: &connection.contract,
                attribute_name: &connection.attribute_name,
            },
            now,
        )
        .await;
        let error = result.as_ref().err().map(ToString::to_string);
        let again = matches!(
            result,
            Err(ImportFailure::Pull(PullError::RateLimited { .. }))
        );
        sqlx::query!(
            "UPDATE price_connections SET
                 last_import_at = CASE WHEN $2::text IS NULL THEN now() ELSE last_import_at END,
                 last_error = $2,
                 import_requested_at = CASE WHEN $3 THEN now() ELSE import_requested_at END
             WHERE id = $1",
            connection.id,
            error,
            again
        )
        .execute(&state.db)
        .await?;
        match result {
            Ok(count) => {
                imported = imported.saturating_add(1);
                rows = rows.saturating_add(count);
            }
            Err(failure) if failure.is_outage() => outages.push(failure.to_string()),
            Err(_) => {}
        }
    }
    if !due.is_empty() && outages.len() == due.len() {
        anyhow::bail!(
            "no price source could be read: {}",
            outages
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    Ok(format!(
        "{imported} of {} price sources imported, {rows} rows written",
        due.len()
    ))
}

/// One connection the job imports.
struct Due<'a> {
    id: Uuid,
    organization_id: Uuid,
    sealed_key: &'a str,
    contract: &'a str,
    attribute_name: &'a str,
}

/// Reads one connection's settings, stores its groups, and writes the rows
/// its contract does not have yet. Returns how many rows it wrote.
async fn import_one(
    state: &AppState,
    client: &reqwest::Client,
    base_url: &str,
    connection: Due<'_>,
    now: OffsetDateTime,
) -> Result<usize, ImportFailure> {
    let key = secrets::open(&state.config.secret_key, connection.sealed_key)?;
    let read = claude_code_prices::read(client, base_url, &key).await?;
    store_groups(&state.db, connection.organization_id, connection.id, &read).await?;
    let contract = TagValue::new(connection.contract)
        .map_err(|error| ImportFailure::Setup(error.to_string()))?;
    let name = TagName::new(connection.attribute_name)
        .map_err(|error| ImportFailure::Setup(error.to_string()))?;
    let log = Log::load(state, connection.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let Some(terms) = fold.contracts().get(&contract) else {
        return Err(ImportFailure::Setup(format!(
            "The contract {contract} is no longer on record. Connect again with the contract \
             your Claude Code sessions run under."
        )));
    };
    let mapped = sqlx::query!(
        "SELECT group_id, model_pricing, settings_updated_at, attribute_key, status
         FROM price_connection_groups WHERE connection_id = $1 ORDER BY position",
        connection.id
    )
    .fetch_all(&state.db)
    .await?;
    // In organization mode nothing imports, so earlier imported rows go back.
    let scopes: Vec<Scope> = mapped
        .into_iter()
        .filter(|_| read.mode != Mode::Organization)
        .filter(|group| group.status == "active")
        .filter_map(|group| {
            let attribute = if group.group_id == DEFAULT_GROUP {
                None
            } else {
                let key = TagValue::new(group.attribute_key.as_deref()?).ok()?;
                Some(PriceAttribute {
                    name: name.clone(),
                    key,
                })
            };
            Some(Scope {
                group: group.group_id,
                attribute,
                pricing: group.model_pricing.as_ref().map(ModelPricing::read),
                from: group.settings_updated_at.unwrap_or(now).date(),
            })
        })
        .collect();
    let (rows, clashes) = claude_code_prices::plan(
        fold.prices(),
        &terms.provider,
        &contract,
        &scopes,
        now.date(),
    );
    set_clashes(&state.db, connection.id, &clashes).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let new: Vec<_> = rows
        .into_iter()
        .map(|row| events::event(Record::PriceRow(row)))
        .collect::<Result<_, _>>()?;
    events::write(state, &log, &new).await?;
    Ok(new.len())
}

async fn set_clashes(db: &PgPool, id: Uuid, clashes: &[Clash]) -> Result<(), ImportFailure> {
    let value = serde_json::to_value(clashes)
        .map_err(|error| ImportFailure::Setup(format!("clashes cannot be stored: {error}")))?;
    sqlx::query!(
        "UPDATE price_connections SET clashes = $2 WHERE id = $1",
        id,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Keeps the groups Anthropic reported, with their attribute values, and
/// drops the ones it no longer reports.
async fn store_groups(
    db: &PgPool,
    organization_id: Uuid,
    id: Uuid,
    read: &ManagedSettings,
) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    sqlx::query!(
        "UPDATE price_connections SET mode = $2 WHERE id = $1",
        id,
        read.mode.as_str()
    )
    .execute(&mut *tx)
    .await?;
    if read.mode == Mode::Organization {
        // No group applies; keep the groups and their values for a switch
        // back.
        return tx.commit().await;
    }
    let ids: Vec<String> = read.groups.iter().map(|group| group.id.clone()).collect();
    sqlx::query!(
        "DELETE FROM price_connection_groups WHERE connection_id = $1 AND NOT (group_id = ANY($2))",
        id,
        &ids
    )
    .execute(&mut *tx)
    .await?;
    for (position, group) in read.groups.iter().enumerate() {
        sqlx::query!(
            "INSERT INTO price_connection_groups
                 (organization_id, connection_id, group_id, position, status, model_pricing,
                  settings_updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (connection_id, group_id) DO UPDATE SET
                 position = EXCLUDED.position,
                 status = EXCLUDED.status,
                 model_pricing = EXCLUDED.model_pricing,
                 settings_updated_at = EXCLUDED.settings_updated_at",
            organization_id,
            id,
            group.id,
            i32::try_from(position).unwrap_or(i32::MAX),
            group.status,
            group.model_pricing,
            group.updated_at
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}
