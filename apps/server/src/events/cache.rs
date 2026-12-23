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
//! Two views are kept: the log without activities ([`Scope::Figures`]),
//! which every figure is folded from, and the log without messages and
//! activities ([`Scope::Reference`]): the price table, contracts, tags,
//! grants and splits a new message is checked against. Telemetry reads only
//! the second, so a burst of it never holds the messages. No formula reads
//! activities, and there are several to each message, so no view keeps
//! them: the event list and the raw export read them from the database
//! ([`super::activities`]).
//!
//! What is kept is held for at most [`WHOLE_READ_EVERY`]: [`start`] lets go
//! of a log once it would be read again anyway, and requests that need the
//! same log at once wait for one read instead of each holding a copy.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::TryStreamExt as _;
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

/// How often [`start`] looks for logs to let go of.
const LET_GO_EVERY: Duration = Duration::from_mins(1);

/// Which part of an organization's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Every event but activities, which no figure is made from.
    Figures,
    /// Every event but messages and activities.
    Reference,
}

impl Scope {
    /// The kinds this view leaves out, as the `kind` column names them.
    fn left_out(self) -> Vec<String> {
        let kinds: &[&str] = match self {
            Self::Figures => &["activity"],
            Self::Reference => &["message", "activity"],
        };
        kinds.iter().map(|&kind| kind.to_owned()).collect()
    }
}

/// Whose log, and which part of it.
type Key = (Uuid, Scope);

struct Entry {
    events: Arc<Vec<Event>>,
    managed: Arc<Vec<Event>>,
    seq: i64,
    read_whole_at: Instant,
    used_at: Instant,
}

impl Entry {
    fn is_old(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.read_whole_at) >= WHOLE_READ_EVERY
    }
}

struct Managed {
    fingerprint: String,
    hooked: Vec<PriceRow>,
    events: Arc<Vec<Event>>,
}

/// The logs one server keeps, shared by every request.
#[derive(Default)]
pub struct LogCache {
    entries: Mutex<HashMap<Key, Entry>>,
    /// Held while the rows are built, so requests at once build them once.
    managed: tokio::sync::Mutex<Option<Managed>>,
    /// One lock per log: whoever holds it reads or extends that log.
    reading: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>,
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

    /// How many logs are held in memory now.
    #[must_use]
    pub fn kept(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Lets go of every log that is due to be read whole again at `now`: it
    /// would only take up memory until then.
    pub fn let_go_of_old(&self, now: Instant) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, entry| !entry.is_old(now));
        // A lock nobody holds or waits for is only in this map.
        self.reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, lock| Arc::strong_count(lock) > 1);
    }

    fn reading(&self, key: Key) -> Arc<tokio::sync::Mutex<()>> {
        let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(reading.entry(key).or_default())
    }

    /// The kept log, unless it is due to be read whole again: then it is
    /// let go of first, so the old and the new list are not both held.
    fn cached(&self, key: Key) -> Option<Cached> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.get(&key)?.is_old(Instant::now()) {
            entries.remove(&key);
            return None;
        }
        let entry = entries.get_mut(&key)?;
        entry.used_at = Instant::now();
        Some(Cached {
            events: Arc::clone(&entry.events),
            managed: Arc::clone(&entry.managed),
            seq: entry.seq,
            read_whole_at: entry.read_whole_at,
        })
    }

    fn keep(&self, key: Key, entry: Entry) {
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
    if let Some(cached) = cache.cached(key)
        && Arc::ptr_eq(&cached.managed, &managed)
        && !has_since(&state.db, organization_id, scope, cached.seq).await?
    {
        cache.tail_reads.fetch_add(1, Ordering::Relaxed);
        return Ok(cached.events);
    }
    // The list has to be read or copied: one request does it, and those
    // that waited find what it kept.
    let reading = cache.reading(key);
    let _one_at_a_time = reading.lock().await;
    let Some(cached) = cache.cached(key) else {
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

/// Whether one part of the log has events with a `seq` above `after`.
async fn has_since(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    scope: Scope,
    after: i64,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM events
             WHERE organization_id = $1 AND seq > $2 AND NOT (kind = ANY($3))
           ) AS "any!""#,
        organization_id,
        after,
        &scope.left_out()
    )
    .fetch_one(db)
    .await?)
}

/// Lets go of old logs for as long as the service runs, so an organization
/// nobody looks at takes up no memory.
pub fn start(state: AppState) {
    // Dropping the handle leaves the task running.
    drop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(LET_GO_EVERY);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            state.logs.let_go_of_old(Instant::now());
        }
    }));
}

/// The events of one part of the log with a `seq` above `after`, and the
/// highest `seq` among them (`after` when there are none).
async fn read_since(
    db: &sqlx::PgPool,
    organization_id: Uuid,
    scope: Scope,
    after: i64,
) -> Result<(Vec<Event>, i64), ApiError> {
    let mut rows = sqlx::query!(
        "SELECT id, recorded_at, recorded_by, supersedes, payload, seq
         FROM events
         WHERE organization_id = $1 AND seq > $2 AND NOT (kind = ANY($3))
         ORDER BY seq",
        organization_id,
        after,
        &scope.left_out()
    )
    .fetch(db);
    let mut highest = after;
    let mut events = Vec::new();
    // Row by row: a payload as JSON takes several times the memory of the
    // event read from it, so the rows are never all held at once.
    while let Some(row) = rows.try_next().await? {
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
    let mut kept = state.logs.managed.lock().await;
    if let Some(kept) = kept.as_ref()
        && kept.fingerprint == fingerprint
        && kept.hooked == hooked
    {
        return Ok(Arc::clone(&kept.events));
    }
    let events = Arc::new(super::managed_rows(state).await?);
    *kept = Some(Managed {
        fingerprint,
        hooked,
        events: Arc::clone(&events),
    });
    Ok(events)
}
