//! The event log (ADR 0022): the one way in to an organization's state. Every
//! write is an event appended here; every figure is the core crate's fold
//! of the log as of a moment. Nothing is updated or deleted.
//!
//! [`Log::load`] reads an organization's events, with the managed price
//! table rows the instance brings (ADR 0024), and [`Log::fold`] folds them.
//! [`append`] writes one event inside a transaction. [`access`] answers who
//! may do what from the grants in the fold. The HTTP side is `GET /events`,
//! `POST /reversals` and `GET /exports/raw`.
//!
//! Owner: the service platform work. Keep this area's code, routes and
//! queries in this folder, and its migrations in `migrations/` named
//! `<timestamp>_events_<what>.sql`.

pub mod access;
pub mod cache;
mod http;
pub mod json;

use std::collections::BTreeSet;
use std::sync::Arc;

use futures_util::TryStreamExt as _;
use sha2::{Digest as _, Sha256};
use sqlx::PgConnection;
use time::OffsetDateTime;
use tokencontroller_core::state::State;
use tokencontroller_core::{
    Currency, Event, EventId, Money, PriceRow, PriceSource, Record, TagValue,
};
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;

pub use http::{RawExportQuery, ReversalRequest, Reversed};

/// This area's routes, relative to `/api/v1`.
#[must_use]
pub fn routes() -> OpenApiRouter<AppState> {
    http::routes()
}

/// The prefix of a managed price table row's event id.
pub const MANAGED_ROW_PREFIX: &str = "prm_";

/// An organization's log, loaded once per request.
#[derive(Debug, Clone)]
pub struct Log {
    pub organization_id: Uuid,
    /// Every event in the order recorded, the managed price table rows
    /// among them. Shared with the server's [`cache`] and other requests:
    /// `Arc::make_mut` copies it before a change.
    pub events: Arc<Vec<Event>>,
}

impl Log {
    /// Reads an organization's log and the managed price table rows: from
    /// the database only what was added since this server last read it
    /// ([`cache`]). Activities are left out: no figure is made from them,
    /// and a log holds several to each message. Read them with
    /// [`activities`] and [`activity`].
    ///
    /// # Errors
    ///
    /// Fails if a query fails or a stored event cannot be read back.
    pub async fn load(state: &AppState, organization_id: Uuid) -> Result<Self, ApiError> {
        Ok(Self {
            organization_id,
            events: cache::load(state, organization_id, cache::Scope::Figures).await?,
        })
    }

    /// Reads an organization's log without its messages and activities:
    /// the price table, contracts, tags, grants, splits and the rest a new
    /// message or activity is checked against with [`Log::check_with`].
    /// Most of a log is messages, so telemetry reads this.
    ///
    /// # Errors
    ///
    /// Fails if a query fails or a stored event cannot be read back.
    pub async fn load_reference(state: &AppState, organization_id: Uuid) -> Result<Self, ApiError> {
        Ok(Self {
            organization_id,
            events: cache::load(state, organization_id, cache::Scope::Reference).await?,
        })
    }

    /// Reads only an organization's grants and their reversals: enough
    /// for [`crate::grants::role_of`], without the whole log. Fold the full
    /// log for anything else.
    ///
    /// # Errors
    ///
    /// Fails if a query fails or a stored event cannot be read back.
    pub async fn load_grants(db: &sqlx::PgPool, organization_id: Uuid) -> Result<Self, ApiError> {
        Ok(Self {
            organization_id,
            events: Arc::new(read_grants(db, organization_id).await?),
        })
    }

    /// The log without the managed price table rows, as the raw export
    /// writes it: the organization's own events alone.
    pub fn own(&self) -> impl Iterator<Item = &Event> {
        self.events
            .iter()
            .filter(|event| !event.id.as_str().starts_with(MANAGED_ROW_PREFIX))
    }

    /// Folds the log as of `as_of`, in US dollars: the price table's
    /// currency. Reports convert at the end.
    ///
    /// # Errors
    ///
    /// [`ApiError::Internal`] when the log cannot be folded, which the
    /// checks on the way in prevent.
    pub fn fold(&self, as_of: OffsetDateTime) -> Result<State, ApiError> {
        State::fold(&self.events, as_of, Currency::USD).map_err(|error| {
            ApiError::Internal(anyhow::anyhow!("the log cannot be folded: {error}"))
        })
    }

    /// The event with this id, if it is in the log.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&Event> {
        self.events.iter().find(|event| event.id.as_str() == id)
    }

    /// The ids of the events a later event recorded up to `as_of`
    /// supersedes.
    #[must_use]
    pub fn superseded(&self, as_of: OffsetDateTime) -> BTreeSet<&EventId> {
        self.events
            .iter()
            .filter(|event| event.recorded_at <= as_of)
            .filter_map(|event| event.supersedes.as_ref())
            .collect()
    }

    /// The ids every reversal in the log names.
    #[must_use]
    pub fn reversed(&self) -> BTreeSet<&EventId> {
        self.events
            .iter()
            .filter_map(|event| match &event.record {
                Record::Reversal(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// Whether an event is in the log and not reversed.
    #[must_use]
    pub fn is_live(&self, id: &EventId) -> bool {
        self.find(id.as_str()).is_some() && !self.reversed().contains(id)
    }

    /// The events whose id starts with `prefix` and that are not reversed,
    /// such as the grants a role gave a person.
    pub fn live_with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a Event> {
        let reversed = self.reversed();
        self.events
            .iter()
            .filter(move |event| event.id.as_str().starts_with(prefix))
            .filter(move |event| !reversed.contains(&event.id))
    }
}

impl Log {
    /// Checks that the log still folds with `new` appended: a split without
    /// weights, an estimate whose bands do not add up or an event that
    /// supersedes a later one is refused here, before anything is written.
    ///
    /// # Errors
    ///
    /// [`ApiError::BadRequest`] naming what is wrong.
    pub fn check_with(&self, new: &[Event]) -> Result<(), ApiError> {
        State::fold_all(
            self.events.iter().chain(new),
            OffsetDateTime::now_utc().saturating_add(time::Duration::days(1)),
            Currency::USD,
        )
        .map(|_| ())
        .map_err(|error| ApiError::BadRequest(error.to_string()))
    }

    /// The moment a new event that supersedes `older` is recorded: `at`,
    /// or just after the older event when `at` is not later than it, since
    /// a superseding event is recorded after the one it replaces.
    #[must_use]
    pub fn after(older: &Event, at: OffsetDateTime) -> OffsetDateTime {
        if at > older.recorded_at {
            at
        } else {
            older
                .recorded_at
                .saturating_add(time::Duration::microseconds(1))
        }
    }
}

/// Checks `new` against the log and appends it in one transaction.
///
/// # Errors
///
/// [`ApiError::BadRequest`] when the log would not fold any more, or
/// whatever [`append_all`] fails with.
pub async fn write(state: &AppState, log: &Log, new: &[Event]) -> Result<(), ApiError> {
    log.check_with(new)?;
    append_all(&state.db, log.organization_id, new).await
}

/// The ids among `ids` that are in an organization's log already.
///
/// # Errors
///
/// Fails if the query fails.
pub async fn existing_ids(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    ids: &[String],
) -> Result<BTreeSet<String>, ApiError> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    Ok(sqlx::query_scalar!(
        "SELECT id FROM events WHERE organization_id = $1 AND id = ANY($2)",
        organization_id,
        ids
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .collect())
}

/// An organization's grants and the reversals of grants, in the order
/// recorded: all a person's role is read from.
async fn read_grants(db: &sqlx::PgPool, organization_id: Uuid) -> Result<Vec<Event>, ApiError> {
    sqlx::query!(
        "SELECT id, recorded_at, recorded_by, supersedes, payload
         FROM events
         WHERE organization_id = $1
           AND (kind = 'grant'
                OR (kind = 'reversal' AND starts_with(payload->>'reversal', $2)))
         ORDER BY recorded_at, id",
        organization_id,
        prefix::GRANT
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .filter_map(|row| {
        stored_event(
            &row.id,
            row.recorded_at,
            row.recorded_by.as_deref(),
            row.supersedes.as_deref(),
            row.payload,
        )
        .transpose()
    })
    .collect()
}

/// The newest `limit` activities of an organization recorded up to `as_of`,
/// in the order recorded: every person's, or only what `person` did or
/// recorded.
///
/// # Errors
///
/// Fails if the query fails or a stored event cannot be read back.
pub async fn activities(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    person: Option<&TagValue>,
    as_of: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Event>, ApiError> {
    let mut rows = sqlx::query!(
        "SELECT id, recorded_at, recorded_by, supersedes, payload
         FROM events
         WHERE organization_id = $1 AND kind = 'activity' AND recorded_at <= $2
           AND ($3::text IS NULL OR recorded_by = $3 OR payload->'activity'->>'person' = $3)
         ORDER BY recorded_at DESC, id DESC
         LIMIT $4",
        organization_id,
        as_of,
        person.map(TagValue::as_str),
        limit
    )
    .fetch(db);
    let mut events = Vec::new();
    while let Some(row) = rows.try_next().await? {
        events.extend(stored_event(
            &row.id,
            row.recorded_at,
            row.recorded_by.as_deref(),
            row.supersedes.as_deref(),
            row.payload,
        )?);
    }
    events.reverse();
    Ok(events)
}

/// The activity with this id, if it is in an organization's log.
///
/// # Errors
///
/// As [`activities`].
pub async fn activity(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    id: &str,
) -> Result<Option<Event>, ApiError> {
    let row = sqlx::query!(
        "SELECT id, recorded_at, recorded_by, supersedes, payload
         FROM events
         WHERE organization_id = $1 AND id = $2 AND kind = 'activity'",
        organization_id,
        id
    )
    .fetch_optional(db)
    .await?;
    row.map_or(Ok(None), |row| {
        stored_event(
            &row.id,
            row.recorded_at,
            row.recorded_by.as_deref(),
            row.supersedes.as_deref(),
            row.payload,
        )
    })
}

/// An event as a row of `events` holds it, or `None` for a kind of
/// record a later version wrote: this version is the way back during a
/// deploy and passes over what it cannot use (ADR 0027).
fn stored_event(
    id: &str,
    recorded_at: OffsetDateTime,
    recorded_by: Option<&str>,
    supersedes: Option<&str>,
    payload: serde_json::Value,
) -> Result<Option<Event>, ApiError> {
    let broken =
        |what: &str| ApiError::Internal(anyhow::anyhow!("event {id} cannot be read: {what}"));
    let Some(record) = Record::read(payload).map_err(|error| broken(&error.to_string()))? else {
        tracing::warn!(
            event = id,
            "passed over an event of a kind this version does not read"
        );
        return Ok(None);
    };
    Ok(Some(Event {
        id: EventId::new(id).map_err(|error| broken(&error.to_string()))?,
        recorded_at,
        supersedes: supersedes
            .map(EventId::new)
            .transpose()
            .map_err(|error| broken(&error.to_string()))?,
        recorded_by: recorded_by
            .map(TagValue::new)
            .transpose()
            .map_err(|error| broken(&error.to_string()))?,
        record,
    }))
}

/// The managed price table rows as events: the built-in rows and the rows
/// of the file `TC_PRICE_TABLE` names, loaded into `managed_price_rows`,
/// and the rows the build's hooks bring. Their ids are the same on every load.
async fn managed_rows(state: &AppState) -> Result<Vec<Event>, ApiError> {
    let rows = sqlx::query!(
        "SELECT provider, model, kind, per_million_nanos, valid_from, loaded_at FROM managed_price_rows"
    )
    .fetch_all(&state.db)
    .await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let kind: tokencontroller_core::TokenKind =
            serde_json::from_value(serde_json::Value::String(row.kind.clone())).map_err(|_| {
                ApiError::Internal(anyhow::anyhow!("{} is not a token kind", row.kind))
            })?;
        let price = PriceRow {
            provider: row.provider,
            model: row.model,
            kind,
            per_million: Money::from_nanos(row.per_million_nanos, Currency::USD),
            valid_from: row.valid_from,
            source: PriceSource::Managed,
            contract: None,
            attribute: None,
        };
        events.push(managed_row_event(&price, row.loaded_at)?);
    }
    for mut price in state.hooks.managed_price_rows(state).await? {
        price.source = PriceSource::Managed;
        let recorded_at = price.valid_from.midnight().assume_utc();
        events.push(managed_row_event(&price, recorded_at)?);
    }
    Ok(events)
}

/// The event of one managed row: its id is a digest of the row's key.
///
/// # Errors
///
/// Never in practice; the id is short.
pub fn managed_row_event(price: &PriceRow, recorded_at: OffsetDateTime) -> Result<Event, ApiError> {
    let digest = Sha256::digest(
        format!(
            "{}\n{}\n{:?}\n{}",
            price.provider, price.model, price.kind, price.valid_from
        )
        .as_bytes(),
    );
    let id = format!(
        "{MANAGED_ROW_PREFIX}{}",
        hex::encode(digest.iter().take(16).copied().collect::<Vec<u8>>())
    );
    Event::new(&id, recorded_at, Record::PriceRow(price.clone()))
        .map_err(|error| ApiError::Internal(error.into()))
}

/// A new event id: a short prefix naming the kind, such as `spl_`, and a
/// random part. Sources that bring their own ids keep them.
#[must_use]
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", Uuid::new_v4().simple())
}

/// The id prefixes of each kind of event, as the ids people see start.
pub mod prefix {
    pub const MESSAGE: &str = "msg_";
    pub const ACTIVITY: &str = "act_";
    pub const BILL: &str = "bil_";
    pub const ESTIMATE: &str = "est_";
    pub const TAG_VALUE: &str = "tag_";
    pub const SHARE: &str = "shr_";
    pub const PRICE_ROW: &str = "prc_";
    pub const ATTRIBUTE_VALUE: &str = "att_";
    pub const PERSON_ATTRIBUTE: &str = "pat_";
    pub const SPLIT: &str = "spl_";
    pub const ACCEPT: &str = "acc_";
    pub const GRANT: &str = "grt_";
    pub const CUTOFF: &str = "cut_";
    pub const SUBMIT: &str = "sub_";
    pub const APPROVAL: &str = "apr_";
    pub const RULE: &str = "rul_";
    pub const CONTRACT_ASSIGNMENT: &str = "con_";
    pub const REVERSAL: &str = "rev_";
    pub const SAVED_REPORT: &str = "rpt_";
}

/// The prefix for a record.
#[must_use]
pub const fn prefix_of(record: &Record) -> &'static str {
    match record {
        Record::Message(_) => prefix::MESSAGE,
        Record::Activity(_) => prefix::ACTIVITY,
        Record::Bill(_) => prefix::BILL,
        Record::Estimate(_) => prefix::ESTIMATE,
        Record::TagValue(_) => prefix::TAG_VALUE,
        Record::Share(_) => prefix::SHARE,
        Record::PriceRow(_) => prefix::PRICE_ROW,
        Record::AttributeValue(_) => prefix::ATTRIBUTE_VALUE,
        Record::PersonAttribute(_) => prefix::PERSON_ATTRIBUTE,
        Record::Split(_) => prefix::SPLIT,
        Record::Accept(_) => prefix::ACCEPT,
        Record::Grant(_) => prefix::GRANT,
        Record::Cutoff(_) => prefix::CUTOFF,
        Record::Submit(_) => prefix::SUBMIT,
        Record::Approval(_) => prefix::APPROVAL,
        Record::Rule(_) => prefix::RULE,
        Record::ContractAssignment(_) => prefix::CONTRACT_ASSIGNMENT,
        Record::Reversal(_) => prefix::REVERSAL,
    }
}

/// A new event for a record, with a fresh id, recorded now.
///
/// # Errors
///
/// Never in practice; the id fits.
pub fn event(record: Record) -> Result<Event, ApiError> {
    let id = new_id(prefix_of(&record));
    Event::new(&id, OffsetDateTime::now_utc(), record)
        .map_err(|error| ApiError::Internal(error.into()))
}

/// A person as the log names them: their email address.
///
/// # Errors
///
/// [`ApiError::Internal`] for an address the core refuses, which the
/// checks on sign-up prevent.
pub fn person(email: &str) -> Result<TagValue, ApiError> {
    TagValue::new(email).map_err(|error| {
        ApiError::Internal(anyhow::anyhow!("{email:?} cannot name a person: {error}"))
    })
}

/// Appends one event to an organization's log.
///
/// # Errors
///
/// [`ApiError::Conflict`] when an event with the same id is already in the
/// log, or a database error.
pub async fn append(
    conn: &mut PgConnection,
    organization_id: Uuid,
    event: &Event,
) -> Result<(), ApiError> {
    let payload = serde_json::to_value(&event.record)
        .map_err(|error| ApiError::Internal(anyhow::anyhow!("event cannot be written: {error}")))?;
    // One writer per organization at a time, until the transaction ends:
    // an organization's rows then commit in the order of their `seq`, which
    // the cache's reads of new rows rely on.
    sqlx::query!(
        r#"SELECT 1 AS "locked!" FROM (SELECT pg_advisory_xact_lock(hashtextextended($1, 7))) AS lock"#,
        organization_id.to_string()
    )
    .fetch_one(&mut *conn)
    .await?;
    let inserted = sqlx::query!(
        "INSERT INTO events (organization_id, id, recorded_at, recorded_by, supersedes, kind, payload)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT DO NOTHING",
        organization_id,
        event.id.as_str(),
        event.recorded_at,
        event.recorded_by.as_ref().map(TagValue::as_str),
        event.supersedes.as_ref().map(EventId::as_str),
        event.record.kind(),
        payload
    )
    .execute(&mut *conn)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict(format!(
            "event {} is already in the log",
            event.id
        )));
    }
    Ok(())
}

/// Appends several events in one transaction.
///
/// # Errors
///
/// As [`append`]; nothing is written when one fails.
pub async fn append_all(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    events: &[Event],
) -> Result<(), ApiError> {
    let mut tx = db.begin().await?;
    for event in events {
        append(&mut tx, organization_id, event).await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};
    use tokencontroller_core::TokenKind;

    fn row() -> PriceRow {
        PriceRow {
            provider: "anthropic".to_owned(),
            model: "claude-sonnet-5".to_owned(),
            kind: TokenKind::INPUT,
            per_million: Money::from_nanos(10_000_000_000, Currency::USD),
            valid_from: date!(2026 - 01 - 01),
            source: PriceSource::Managed,
            contract: None,
            attribute: None,
        }
    }

    #[test]
    fn a_managed_row_keeps_its_id_from_one_load_to_the_next() {
        let at = datetime!(2026-10-01 00:00 UTC);
        let first = managed_row_event(&row(), at).unwrap();
        let second = managed_row_event(&row(), at).unwrap();
        assert_eq!(first.id, second.id);
        assert!(first.id.as_str().starts_with(MANAGED_ROW_PREFIX));
        let mut other = row();
        other.kind = TokenKind::OUTPUT;
        assert_ne!(managed_row_event(&other, at).unwrap().id, first.id);
    }

    #[test]
    fn new_ids_carry_their_kinds_prefix() {
        let event = event(Record::Cutoff(date!(2026 - 03 - 31))).unwrap();
        assert!(event.id.as_str().starts_with("cut_"));
        assert_eq!(prefix_of(&Record::Reversal(event.id)), "rev_");
        assert_ne!(new_id("x_"), new_id("x_"));
    }

    #[test]
    fn a_log_knows_what_is_reversed() {
        let split = event(Record::Cutoff(date!(2026 - 03 - 31))).unwrap();
        let reversal = event(Record::Reversal(split.id.clone())).unwrap();
        let log = Log {
            organization_id: Uuid::nil(),
            events: vec![split.clone(), reversal.clone()].into(),
        };
        assert!(!log.is_live(&split.id));
        assert!(log.is_live(&reversal.id));
        assert!(log.find(split.id.as_str()).is_some());
        assert_eq!(log.live_with_prefix("cut_").count(), 0);
        assert_eq!(log.live_with_prefix("rev_").count(), 1);
        assert_eq!(log.own().count(), 2);
    }

    #[test]
    fn a_log_knows_what_is_superseded_as_of_a_moment() {
        let first = event(Record::Cutoff(date!(2026 - 03 - 31))).unwrap();
        let mut second = event(Record::Cutoff(date!(2026 - 04 - 30))).unwrap();
        second.supersedes = Some(first.id.clone());
        let log = Log {
            organization_id: Uuid::nil(),
            events: vec![first.clone(), second.clone()].into(),
        };
        let now = OffsetDateTime::now_utc();
        assert!(log.superseded(now).contains(&first.id));
        assert!(!log.superseded(now).contains(&second.id));
        let before = second.recorded_at - time::Duration::seconds(1);
        assert!(log.superseded(before).is_empty());
    }

    #[test]
    fn people_are_named_by_email() {
        assert_eq!(
            person("mara@kestrel.example").unwrap().as_str(),
            "mara@kestrel.example"
        );
        assert!(person("").is_err());
    }
}
