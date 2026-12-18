//! Organizations' logs kept in memory between requests, so a request reads
//! only the events added since the last one instead of the whole log
//! (proposal 1 of the 2026-11 architecture review).
//!
//! Each server keeps, per organization, the events it read and the
//! highest `seq` among them. A load reads the rows with a higher `seq`,
//! adds them and hands every request the same shared list. That is right
//! only if a row with a lower `seq` can never become visible after one
//! with a higher `seq`: [`super::append`] takes a lock per organization
//! for the rest of its transaction, so the writes of one organization
//! commit in the order of their `seq`. A server reads the whole log again
//! every [`WHOLE_READ_EVERY`] all the same, which also covers a revision
//! during a deploy that does not take the lock yet.
//!
//! Two views are kept: the whole log ([`Scope::Whole`]) and the log
//! without messages and activities ([`Scope::Reference`]): the price
//! table, contracts, tags, grants and splits a new message is checked
//! against. Telemetry reads only the second, so a burst of it never holds
//! the whole log.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokencontroller_core::{Event, PriceRow};
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;

/// How long a server goes on reading only new rows before it reads an
/// organization's whole log again.
pub const WHOLE_READ_EVERY: Duration = Duration::from_mins(10);

/// How many organizations' logs one server keeps; the one used longest
/// ago goes first.
pub const KEPT_ORGANIZATIONS: usize = 200;

/// The kinds the reference view leaves out, as the `kind` column names them.
pub const NOT_IN_REFERENCE: [&str; 2] = ["message", "activity"];

/// Which part of an organization's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Every event.
    Whole,
    /// Every event but messages and activities.
    Reference,
}

impl Scope {
    /// The kinds this view leaves out.
    fn left_out(self) -> Vec<String> {
        match self {
            Self::Whole => Vec::new(),
            Self::Reference => NOT_IN_REFERENCE
                .iter()
                .map(|&kind| kind.to_owned())
                .collect(),
        }
    }
}

struct Entry {
    events: Arc<Vec<Event>>,
    managed: Arc<Vec<Event>>,
    seq: i64,
    read_whole_at: Instant,
    used_at: Instant,
}

struct Managed {
    fingerprint: String,
    hooked: Vec<PriceRow>,
    events: Arc<Vec<Event>>,
}

/// The logs one server keeps, shared by every request.
#[derive(Default)]
pub struct LogCache {
    entries: Mutex<HashMap<(Uuid, Scope), Entry>>,
    managed: Mutex<Option<Managed>>,
    whole_reads: AtomicU64,
    tail_reads: AtomicU64,
}

impl std::fmt::Debug for LogCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LogCache")
            .field("whole_reads", &self.whole_reads())
            .field("tail_reads", &self.tail_reads())
            .finish_non_exhaustive()
    }
}

impl LogCache {
    /// How many times a whole log was read from the database.
    #[must_use]
    pub fn whole_reads(&self) -> u64 {
        self.whole_reads.load(Ordering::Relaxed)
    }

    /// How many times only the new rows of a log were read.
    #[must_use]
    pub fn tail_reads(&self) -> u64 {
        self.tail_reads.load(Ordering::Relaxed)
    }

    fn cached(&self, key: (Uuid, Scope)) -> Option<Cached> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = entries.get_mut(&key)?;
        entry.used_at = Instant::now();
        Some(Cached {
            events: Arc::clone(&entry.events),
            managed: Arc::clone(&entry.managed),
            seq: entry.seq,
            read_whole_at: entry.read_whole_at,
        })
    }

    fn keep(&self, key: (Uuid, Scope), entry: Entry) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries
            .get(&key)
            .is_some_and(|kept| kept.seq > entry.seq && kept.read_whole_at >= entry.read_whole_at)
        {
            return;
        }
        entries.insert(key, entry);
        while entries.len() > KEPT_ORGANIZATIONS.saturating_mul(2) {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.used_at)
                .map(|(key, _)| *key)
            else {
                break;
            };
            entries.remove(&oldest);
        }
    }
}

struct Cached {
    events: Arc<Vec<Event>>,
    managed: Arc<Vec<Event>>,
    seq: i64,
    read_whole_at: Instant,
}

/// One part of an organization's log with the managed price table rows,
/// in the order recorded, read from the database only as far as needed.
///
/// # Errors
///
/// Fails if a query fails or a stored event cannot be read back.
pub async fn load(
    state: &AppState,
    organization_id: Uuid,
    scope: Scope,
) -> Result<Arc<Vec<Event>>, ApiError> {
    let cache = &state.logs;
    let managed = managed(state).await?;
    let key = (organization_id, scope);
    let cached = cache
        .cached(key)
        .filter(|cached| cached.read_whole_at.elapsed() < WHOLE_READ_EVERY);
    let Some(cached) = cached else {
        cache.whole_reads.fetch_add(1, Ordering::Relaxed);
        let (own, seq) = read_since(&state.db, organization_id, scope, 0).await?;
        let mut events = own;
        events.extend(managed.iter().cloned());
        sort(&mut events);
        let events = Arc::new(events);
        let now = Instant::now();
        cache.keep(
            key,
            Entry {
                events: Arc::clone(&events),
                managed,
                seq,
                read_whole_at: now,
                used_at: now,
            },
        );
        return Ok(events);
    };
    cache.tail_reads.fetch_add(1, Ordering::Relaxed);
    let (tail, seq) = read_since(&state.db, organization_id, scope, cached.seq).await?;
    let same_prices = Arc::ptr_eq(&cached.managed, &managed);
    if tail.is_empty() && same_prices {
        return Ok(cached.events);
    }
    let mut events: Vec<Event> = if same_prices {
        cached.events.iter().cloned().collect()
    } else {
        cached
            .events
            .iter()
            .filter(|event| !event.id.as_str().starts_with(super::MANAGED_ROW_PREFIX))
            .chain(managed.iter())
            .cloned()
            .collect()
    };
    events.extend(tail);
    sort(&mut events);
    let events = Arc::new(events);
    cache.keep(
        key,
        Entry {
            events: Arc::clone(&events),
            managed,
            seq: seq.max(cached.seq),
            read_whole_at: cached.read_whole_at,
            used_at: Instant::now(),
        },
    );
    Ok(events)
}

fn sort(events: &mut [Event]) {
    events.sort_by(|a, b| {
        a.recorded_at
            .cmp(&b.recorded_at)
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The events of one part of the log with a `seq` above `after`, and the
/// highest `seq` among them (`after` when there are none).
async fn read_since(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    scope: Scope,
    after: i64,
) -> Result<(Vec<Event>, i64), ApiError> {
    let rows = sqlx::query!(
        "SELECT id, recorded_at, recorded_by, supersedes, payload, seq
         FROM events
         WHERE organization_id = $1 AND seq > $2 AND NOT (kind = ANY($3))
         ORDER BY seq",
        organization_id,
        after,
        &scope.left_out()
    )
    .fetch_all(db)
    .await?;
    let mut highest = after;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        highest = highest.max(row.seq);
        if let Some(event) = super::stored_event(
            &row.id,
            row.recorded_at,
            row.recorded_by.as_deref(),
            row.supersedes.as_deref(),
            row.payload,
        )? {
            events.push(event);
        }
    }
    Ok((events, highest))
}

/// The managed price table rows as events, built again only when the
/// stored rows or the rows the build's hooks bring changed. The same list
/// comes back while nothing changed, so a cached log can tell.
async fn managed(state: &AppState) -> Result<Arc<Vec<Event>>, ApiError> {
    let fingerprint = sqlx::query_scalar!(
        r#"SELECT md5(coalesce(string_agg(
                concat_ws('|', provider, model, kind, per_million_nanos, valid_from, loaded_at),
                ',' ORDER BY provider, model, kind, valid_from), '')) AS "fingerprint!"
           FROM managed_price_rows"#
    )
    .fetch_one(&state.db)
    .await?;
    let hooked = state.hooks.managed_price_rows(state).await?;
    {
        let kept = state
            .logs
            .managed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = kept.as_ref()
            && kept.fingerprint == fingerprint
            && kept.hooked == hooked
        {
            return Ok(Arc::clone(&kept.events));
        }
    }
    let events = Arc::new(super::managed_rows(state).await?);
    *state
        .logs
        .managed
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(Managed {
        fingerprint,
        hooked,
        events: Arc::clone(&events),
    });
    Ok(events)
}
