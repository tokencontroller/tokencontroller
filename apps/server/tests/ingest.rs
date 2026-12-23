//! Ingest against a real Postgres database: telemetry and session records
//! become message events, splits divide a session, rules and defaults tag
//! the lines, and the price table gives every figure.

use std::collections::BTreeMap;
use std::sync::Arc;

use sqlx::PgPool;
use time::OffsetDateTime;
use time::macros::{date, datetime};
use tokencontroller_core::rules::Scope;
use tokencontroller_core::{
    Currency, DateRange, Filter, Money, NoExtension, PriceRow, Record, TagName, TagValue,
    TagValueRecord, Tags, TokenCounts, TokenKind,
};
use tokencontroller_server::events::cache::WHOLE_READ_EVERY;
use tokencontroller_server::events::{self, Log};
use tokencontroller_server::ingest::entry::NewTokenEntry;
use tokencontroller_server::ingest::model::{PersonId, TelemetryHarness, TelemetryMessage};
use tokencontroller_server::ingest::store::{self, StoredEntry, TelemetryOutcome};
use tokencontroller_server::organizations::rules::{NewRule, parse_rule};
use tokencontroller_server::{AppState, Config, price_table};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

fn config() -> Config {
    Config {
        database_url: "postgres://unused".to_owned(),
        public_url: "http://localhost:8080".to_owned(),
        secret_key: "0123456789abcdef0123456789abcdef".to_owned(),
        smtp_url: None,
        smtp_from: None,
        price_table: None,
        rates_refresh: false,
        classifier: None,
    }
}

struct Kestrel {
    state: AppState,
    organization_id: Uuid,
    mara: TagValue,
}

/// Kestrel Digital with Mara as its org manager, the feature values KD-214
/// and KD-215 under the project shop, and a managed price of 10 US dollars
/// per million input tokens for the model the tests send.
async fn kestrel(pool: &PgPool) -> TestResult<Kestrel> {
    let state = AppState::new(pool.clone(), config(), Arc::new(NoExtension));
    let mut conn = pool.acquire().await?;
    let created = tokencontroller_server::organizations::create(
        &mut conn,
        "Kestrel Digital",
        "mara@kestrel.example",
    )
    .await
    .map_err(|error| error.to_string())?;
    let organization_id = created.organization_id;
    let shop = value("project", "shop", &[])?;
    let kd_214 = value("feature", "KD-214", &[("project", "shop")])?;
    let kd_215 = value("feature", "KD-215", &[("project", "shop")])?;
    events::append_all(pool, organization_id, &[shop, kd_214, kd_215]).await?;
    price_table::store_managed(pool, &[price("claude-sonnet-5", TokenKind::INPUT, "10")?]).await?;
    Ok(Kestrel {
        state,
        organization_id,
        mara: TagValue::new("mara@kestrel.example")?,
    })
}

fn value(
    name: &str,
    key: &str,
    defaults: &[(&str, &str)],
) -> TestResult<tokencontroller_core::Event> {
    let mut tags = Tags::new();
    for (name, key) in defaults {
        tags.insert(TagName::new(name)?, TagValue::new(key)?);
    }
    Ok(events::event(Record::TagValue(TagValueRecord {
        name: TagName::new(name)?,
        key: TagValue::new(key)?,
        title: None,
        description: None,
        source_id: None,
        source_status: None,
        defaults: tags,
        contract: None,
    }))?)
}

fn price(model: &str, kind: TokenKind, per_million: &str) -> TestResult<PriceRow> {
    Ok(PriceRow {
        provider: "anthropic".to_owned(),
        model: model.to_owned(),
        kind,
        per_million: Money::parse(per_million, Currency::USD)?,
        valid_from: date!(2020 - 01 - 01),
        source: tokencontroller_core::PriceSource::Managed,
        contract: None,
        attribute: None,
    })
}

/// A Claude Code call Mara made, as telemetry reports it.
fn call(session: &str, id: &str, at: OffsetDateTime, input: u64) -> TelemetryMessage {
    TelemetryMessage {
        harness: TelemetryHarness::ClaudeCode,
        provider: Some("anthropic".to_owned()),
        session_id: session.to_owned(),
        message_id: id.to_owned(),
        model: "claude-sonnet-5".to_owned(),
        occurred_at: at,
        tokens: TokenCounts::common(input, 0, 0, 0),
        reported_cost: None,
        person_ids: vec![PersonId::new("user.email", "mara@kestrel.example")],
        repository: None,
        attributes: BTreeMap::new(),
    }
}

/// A session record with the fields the test leaves out filled in.
fn entry(value: &serde_json::Value) -> TestResult<NewTokenEntry> {
    let mut full = serde_json::json!({
        "agent_harness": "claude-code",
        "model": "claude-sonnet-5",
        "started_at": "2026-10-05T09:00:00Z",
        "ended_at": "2026-10-05T09:30:00Z",
        "tokens": { "input": 100, "output": 0, "cache_read": 0, "cache_write": 0 },
    });
    if let (Some(full), Some(given)) = (full.as_object_mut(), value.as_object()) {
        for (key, value) in given {
            full.insert(key.clone(), value.clone());
        }
    }
    Ok(serde_json::from_value(full)?)
}

async fn record(kestrel: &Kestrel, calls: Vec<TelemetryMessage>) -> TestResult<TelemetryOutcome> {
    Ok(store::store_telemetry(&kestrel.state, kestrel.organization_id, calls).await?)
}

async fn submit(kestrel: &Kestrel, entries: Vec<NewTokenEntry>) -> TestResult<Vec<StoredEntry>> {
    let mut checked = Vec::new();
    for entry in entries {
        checked.push(entry.check().map_err(|error| error.to_string())?);
    }
    Ok(store::store_entries(
        &kestrel.state,
        kestrel.organization_id,
        &kestrel.mara,
        checked,
    )
    .await?)
}

async fn fold(kestrel: &Kestrel) -> TestResult<tokencontroller_core::state::State> {
    let log = Log::load(&kestrel.state, kestrel.organization_id).await?;
    Ok(log.fold(datetime!(2027-01-01 00:00 UTC))?)
}

const OCTOBER: DateRange = DateRange {
    from: date!(2026 - 10 - 01),
    to: date!(2026 - 10 - 31),
};

fn usd(text: &str) -> Money {
    Money::parse(text, Currency::USD).unwrap_or_else(|_| Money::zero(Currency::USD))
}

async fn message_events(pool: &PgPool, session: &str) -> TestResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM message_events WHERE session_id = $1")
            .bind(session)
            .fetch_one(pool)
            .await?,
    )
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_counts_each_model_call_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let calls = vec![
        call("s1", "msg_1", datetime!(2026-10-05 09:00 UTC), 300_000),
        call("s1", "msg_2", datetime!(2026-10-05 09:10 UTC), 700_000),
    ];
    let first = record(&kestrel, calls.clone()).await.unwrap();
    assert_eq!(first.new_messages, 2);
    assert_eq!(first.known_messages, 0);
    let again = record(&kestrel, calls).await.unwrap();
    assert_eq!(again.new_messages, 0);
    assert_eq!(again.known_messages, 2);
    assert_eq!(message_events(&pool, "s1").await.unwrap(), 2);

    let fold = fold(&kestrel).await.unwrap();
    assert_eq!(fold.lines().len(), 2);
    assert!(fold.lines().iter().all(|line| line.person == kestrel.mara));
    // One million input tokens at 10 US dollars per million.
    let cost = fold.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    assert_eq!(cost.amount, usd("10.00"));
    assert!(cost.not_priced_models.is_empty());
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_session_record_adds_the_calls_telemetry_missed(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    record(
        &kestrel,
        vec![
            call("s1", "msg_1", datetime!(2026-10-05 09:00 UTC), 30),
            call("s1", "msg_2", datetime!(2026-10-05 09:10 UTC), 70),
        ],
    )
    .await
    .unwrap();
    let sent = entry(&serde_json::json!({
        "session_id": "s1",
        "tokens": { "input": 105, "output": 0, "cache_read": 0, "cache_write": 0 },
        "messages": [
            { "message_id": "msg_1", "at": "2026-10-05T09:00:00Z", "tokens": { "input": 30, "output": 0, "cache_read": 0, "cache_write": 0 } },
            { "message_id": "msg_2", "at": "2026-10-05T09:10:00Z", "tokens": { "input": 70, "output": 0, "cache_read": 0, "cache_write": 0 } },
            { "message_id": "msg_3", "at": "2026-10-05T09:20:00Z", "tokens": { "input": 5, "output": 0, "cache_read": 0, "cache_write": 0 } },
        ],
    }))
    .unwrap();
    let stored = submit(&kestrel, vec![sent]).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].session_id, "s1");
    assert_eq!(stored[0].messages, 3);
    assert_eq!(message_events(&pool, "s1").await.unwrap(), 3);
    let fold = fold(&kestrel).await.unwrap();
    let input: u64 = fold
        .messages()
        .filter_map(|message| message.value.tokens.as_ref())
        .map(|tokens| tokens.get(&tokencontroller_core::TokenKind::INPUT))
        .sum();
    assert_eq!(input, 105, "each call counts once");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_record_without_messages_is_one_message_under_its_session(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let sent = entry(&serde_json::json!({ "session_id": "s2", "feature": "KD-214" })).unwrap();
    let stored = submit(&kestrel, vec![sent]).await.unwrap();
    assert_eq!(stored[0].messages, 1);
    assert_eq!(stored[0].label, "direct");
    assert!(stored[0].unknown_tags.is_empty(), "KD-214 is a known tag");
    assert_eq!(message_events(&pool, "s2").await.unwrap(), 1);

    // Without a session id the local id stands in; without either, a fresh one.
    let local = entry(&serde_json::json!({ "local_id": "desk:7" })).unwrap();
    let stored = submit(&kestrel, vec![local]).await.unwrap();
    assert_eq!(stored[0].session_id, "desk:7");
    let fresh = entry(&serde_json::json!({})).unwrap();
    let stored = submit(&kestrel, vec![fresh]).await.unwrap();
    assert!(stored[0].session_id.starts_with("entry-"));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_same_local_id_adds_nothing(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let first = entry(&serde_json::json!({ "local_id": "support-desk:1" })).unwrap();
    let second = entry(&serde_json::json!({
        "local_id": "support-desk:1",
        "tokens": { "input": 250, "output": 0, "cache_read": 0, "cache_write": 0 },
    }))
    .unwrap();
    let a = submit(&kestrel, vec![first]).await.unwrap();
    let b = submit(&kestrel, vec![second]).await.unwrap();
    assert_eq!(a[0].session_id, b[0].session_id);
    assert_eq!(a[0].cost, b[0].cost);
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(messages, 1);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_refused_batch_leaves_its_local_ids_free_for_the_next_try(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // The batch is refused as a whole: the second entry names a tag the
    // organization has not. The first entry carries a local id.
    let good = entry(&serde_json::json!({ "local_id": "desk:42" })).unwrap();
    let bad =
        entry(&serde_json::json!({ "local_id": "desk:43", "tags": { "guild": "rust" } })).unwrap();
    assert!(submit(&kestrel, vec![good, bad]).await.is_err());
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(messages, 0, "nothing of a refused batch is stored");

    // Sent again without the mistake, both entries are stored: the refused
    // batch did not use up their local ids.
    let good = entry(&serde_json::json!({ "local_id": "desk:42" })).unwrap();
    let fixed = entry(&serde_json::json!({ "local_id": "desk:43" })).unwrap();
    let stored = submit(&kestrel, vec![good, fixed]).await.unwrap();
    assert_eq!(stored.len(), 2);
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(messages, 2);

    // And a third time, the same two add nothing, nor does a batch that
    // carries one new id twice: its first copy is stored, the second adds
    // nothing.
    let good = entry(&serde_json::json!({ "local_id": "desk:42" })).unwrap();
    let fixed = entry(&serde_json::json!({ "local_id": "desk:43" })).unwrap();
    submit(&kestrel, vec![good, fixed]).await.unwrap();
    let twice = entry(&serde_json::json!({ "local_id": "desk:44" })).unwrap();
    let again = entry(&serde_json::json!({ "local_id": "desk:44" })).unwrap();
    let stored = submit(&kestrel, vec![twice, again]).await.unwrap();
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].session_id, stored[1].session_id);
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(messages, 3);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_split_divides_the_session_by_fraction(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let sent = entry(&serde_json::json!({
        "session_id": "s4",
        "tokens": { "input": 1_000_000, "output": 0, "cache_read": 0, "cache_write": 0 },
        "splits": [
            { "fraction": "0.6", "tags": { "feature": "KD-214" } },
            { "fraction": 0.4, "tags": { "feature": "KD-215" } }
        ]
    }))
    .unwrap();
    let stored = submit(&kestrel, vec![sent]).await.unwrap();
    assert_eq!(stored[0].cost.as_deref(), Some("10.00"));
    let fold = fold(&kestrel).await.unwrap();
    let mut parts: Vec<(String, Money)> = fold
        .lines()
        .iter()
        .map(|line| {
            (
                line.tags
                    .get(&TagName::feature())
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                line.amount,
            )
        })
        .collect();
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        parts,
        [
            ("KD-214".to_owned(), usd("6.00")),
            ("KD-215".to_owned(), usd("4.00")),
        ]
    );
    // Both parts bring the project the feature belongs to.
    assert!(fold.lines().iter().all(|line| {
        line.tags
            .get(&TagName::project())
            .is_some_and(|key| key.as_str() == "shop")
    }));
    let mut shop = Tags::new();
    shop.insert(TagName::project(), TagValue::new("shop").unwrap());
    assert_eq!(
        fold.cost(&Filter(shop), OCTOBER).unwrap().amount,
        usd("10.00")
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_organization_rule_reads_the_feature_from_the_branch(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let rule = parse_rule(
        &NewRule {
            name: "feature key in branch".to_owned(),
            order: None,
            signal: "branch".to_owned(),
            pattern: r"(?P<key>KD-\d+)".to_owned(),
            tag_name: "feature".to_owned(),
            key: None,
        },
        Scope::Organization,
        1,
    )
    .unwrap();
    let rule = events::event(Record::Rule(rule)).unwrap();
    events::append_all(&pool, kestrel.organization_id, &[rule])
        .await
        .unwrap();

    let sent = entry(&serde_json::json!({
        "session_id": "s5",
        "signals": { "branch": "feature/KD-215-cart-total" },
    }))
    .unwrap();
    submit(&kestrel, vec![sent]).await.unwrap();
    // A key that is no value on record does not match.
    let unknown = entry(&serde_json::json!({
        "session_id": "s6",
        "signals": { "branch": "feature/KD-999-nothing" },
    }))
    .unwrap();
    submit(&kestrel, vec![unknown]).await.unwrap();

    let fold = fold(&kestrel).await.unwrap();
    let feature_of = |session: &str| {
        fold.lines()
            .iter()
            .find(|line| line.session_id.as_str() == session)
            .and_then(|line| line.tags.get(&TagName::feature()))
            .map(ToString::to_string)
    };
    assert_eq!(feature_of("s5").as_deref(), Some("KD-215"));
    assert_eq!(feature_of("s6"), None);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_keeps_the_tags_on_the_tag_list_and_the_members_email(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO people (organization_id, email, name, joined_at) VALUES ($1, 'tom@kestrel.example', 'Tom', now())",
    )
    .bind(kestrel.organization_id)
    .execute(&pool)
    .await
    .unwrap();
    let mut first = call("s7", "msg_1", datetime!(2026-10-05 09:00 UTC), 10);
    first.repository = Some("github.com/kestrel/storefront".to_owned());
    first.person_ids = vec![PersonId::new("user.email", "Tom@kestrel.example")];
    first
        .attributes
        .insert("project".to_owned(), "shop".to_owned());
    first
        .attributes
        .insert("team".to_owned(), "platform".to_owned());
    first
        .attributes
        .insert("os.type".to_owned(), "linux".to_owned());
    // Another session: in Tom's own, a call would follow him (ADR 0049).
    let mut second = call("s8", "msg_2", datetime!(2026-10-05 09:05 UTC), 10);
    second.person_ids = vec![PersonId::new("user.email", "nobody@elsewhere.example")];
    record(&kestrel, vec![first, second]).await.unwrap();

    let fold = fold(&kestrel).await.unwrap();
    let mut messages: Vec<_> = fold
        .messages()
        .map(|message| message.value.clone())
        .collect();
    messages.sort_by(|a, b| a.message_id.cmp(&b.message_id));
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].person.as_str(), "tom@kestrel.example");
    let tag = |name: &str| {
        messages[0]
            .tags
            .get(&TagName::new(name).unwrap())
            .map(ToString::to_string)
    };
    // A tag name is the sender's own assignment; an attribute name such as
    // team is no tag the sender sets. It stays a signal.
    assert_eq!(tag("project").as_deref(), Some("shop"));
    assert_eq!(tag("team"), None);
    assert_eq!(
        messages[0].signals.resource.get("team").map(String::as_str),
        Some("platform")
    );
    assert!(messages[0].tags.get(&TagName::new("os").unwrap()).is_none());
    assert_eq!(
        messages[0].signals.repository.as_deref(),
        Some("kestrel/storefront")
    );
    assert_eq!(
        messages[0]
            .signals
            .resource
            .get("os.type")
            .map(String::as_str),
        Some("linux")
    );
    // An address that is no member's is nobody's: never the token's
    // creator's. The address stays a signal, so an org manager can see
    // whom to add it to.
    assert_eq!(messages[1].person.as_str(), store::NO_PERSON);
    assert_eq!(
        messages[1]
            .signals
            .resource
            .get("user.email")
            .map(String::as_str),
        Some("nobody@elsewhere.example")
    );
    // A member's message keeps the id that named them, and says by which
    // attribute: the agent's claim, which nobody checked.
    assert_eq!(
        messages[0]
            .signals
            .resource
            .get(store::PERSON_BY)
            .map(String::as_str),
        Some("user.email")
    );
    assert!(messages[0].signals.resource.contains_key("user.email"));
    assert!(!messages[1].signals.resource.contains_key(store::PERSON_BY));
}

/// Adds Tom to Kestrel with his other ids.
async fn tom(kestrel: &Kestrel, other_ids: &[&str]) -> TestResult<()> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (organization_id, email, name, joined_at) VALUES ($1, 't.lindqvist@kestrel.example', 'Tom', now()) RETURNING id",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&kestrel.state.db)
    .await?;
    let ids: Vec<String> = other_ids.iter().map(|id| (*id).to_owned()).collect();
    let mut conn = kestrel.state.db.acquire().await?;
    tokencontroller_server::organizations::other_ids::set(
        &mut conn,
        kestrel.organization_id,
        id,
        &ids,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(())
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_finds_the_person_by_the_first_id_that_names_a_member(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    tom(&kestrel, &["tom.home@example.com", "account-7f3a"])
        .await
        .unwrap();
    let at = datetime!(2026-10-05 09:00 UTC);
    let named = |id: &str, ids: &[(&str, &str)]| {
        let mut sent = call("s20", id, at, 100_000);
        sent.person_ids = ids
            .iter()
            .map(|(attribute, value)| PersonId::new(attribute, value))
            .collect();
        sent
    };
    record(
        &kestrel,
        vec![
            // The claude.ai login Tom added as an other id, in other case.
            named("m1", &[("user.email", "Tom.Home@Example.COM")]),
            // A cloud route: enduser.id as Anthropic suggests.
            named("m2", &[("enduser.id", "T.Lindqvist@kestrel.example")]),
            // An unknown login, then the enduser.id an admin set: the
            // first id that names a member decides.
            named(
                "m3",
                &[
                    ("user.email", "someone@else.example"),
                    ("enduser.id", "t.lindqvist@kestrel.example"),
                ],
            ),
            // An account id only an other id can name.
            named("m4", &[("user.account_uuid", "ACCOUNT-7f3a")]),
            // The email wins over later ids.
            named(
                "m5",
                &[
                    ("user.email", "mara@kestrel.example"),
                    ("user.account_uuid", "account-7f3a"),
                ],
            ),
            // Nothing that names anyone.
            named("m6", &[]),
            named("m7", &[("user.id", "4b8f0a7c")]),
        ],
    )
    .await
    .unwrap();
    let fold = fold(&kestrel).await.unwrap();
    let person_of = |id: &str| {
        fold.messages()
            .find(|message| message.value.message_id.as_str() == id)
            .map(|message| message.value.person.to_string())
            .unwrap()
    };
    for id in ["m1", "m2", "m3", "m4"] {
        assert_eq!(person_of(id), "t.lindqvist@kestrel.example", "{id}");
    }
    assert_eq!(person_of("m5"), "mara@kestrel.example");
    assert_eq!(person_of("m6"), store::NO_PERSON);
    assert_eq!(person_of("m7"), store::NO_PERSON);
    // Reports show nobody's cost as its own person, not on the token's
    // creator.
    let mut nobody = Tags::new();
    nobody.insert(TagName::person(), TagValue::new(store::NO_PERSON).unwrap());
    assert_eq!(
        fold.cost(&Filter(nobody), OCTOBER).unwrap().amount,
        usd("2.00")
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_team_the_sender_names_never_sets_the_persons_team(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let web = events::event(Record::AttributeValue(
        tokencontroller_core::AttributeValue {
            name: TagName::new("team").unwrap(),
            key: TagValue::new("web").unwrap(),
            title: None,
            defaults: Tags::new(),
        },
    ))
    .unwrap();
    events::append_all(&pool, kestrel.organization_id, &[web])
        .await
        .unwrap();
    // Mara is in no team. Her agent sends OTEL_RESOURCE_ATTRIBUTES with
    // team=web.
    let mut sent = call("s21", "m1", datetime!(2026-10-05 09:00 UTC), 1_000_000);
    sent.attributes.insert("team".to_owned(), "web".to_owned());
    sent.attributes
        .insert("department".to_owned(), "engineering".to_owned());
    record(&kestrel, vec![sent]).await.unwrap();

    let fold = fold(&kestrel).await.unwrap();
    let line = fold.lines().first().unwrap();
    assert_eq!(line.person, kestrel.mara);
    assert!(!line.tags.contains(&TagName::new("team").unwrap()));
    assert!(!line.tags.contains(&TagName::new("department").unwrap()));
    let mut team_web = Tags::new();
    team_web.insert(TagName::new("team").unwrap(), TagValue::new("web").unwrap());
    assert_eq!(
        fold.cost(&Filter(team_web), OCTOBER).unwrap().amount,
        usd("0.00")
    );
    assert_eq!(
        fold.cost(&Filter(Tags::new()), OCTOBER).unwrap().amount,
        usd("10.00")
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_price_row_prices_messages_whose_model_was_unknown(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let sent = entry(&serde_json::json!({
        "session_id": "s8",
        "model": "claude-brand-new",
        "tokens": { "input": 2_000_000, "output": 0, "cache_read": 0, "cache_write": 0 },
    }))
    .unwrap();
    let stored = submit(&kestrel, vec![sent]).await.unwrap();
    // Not priced yet is never zero: the answer has no cost and says so.
    assert_eq!(stored[0].cost, None);
    assert_eq!(stored[0].not_priced_yet, 1);
    let before = fold(&kestrel).await.unwrap();
    let cost = before.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    assert_eq!(cost.amount, usd("0.00"));
    assert_eq!(cost.not_priced_models.len(), 1);

    price_table::store_managed(
        &pool,
        &[price("claude-brand-new", TokenKind::INPUT, "3").unwrap()],
    )
    .await
    .unwrap();
    let after = fold(&kestrel).await.unwrap();
    let cost = after.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    // Two million tokens at 3 US dollars per million.
    assert_eq!(cost.amount, usd("6.00"));
    assert!(cost.not_priced_models.is_empty());
}

/// Token kinds are open names (ADR 0028): the managed table may price a
/// kind beyond the first four, such as a one-hour cache write.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_managed_table_prices_a_one_hour_cache_write(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    price_table::store_managed(
        &pool,
        &[price("claude-sonnet-5", TokenKind::CACHE_WRITE_1H, "20").unwrap()],
    )
    .await
    .unwrap();
    let sent = entry(&serde_json::json!({
        "session_id": "s9",
        "model": "claude-sonnet-5",
        "tokens": { "input": 1_000_000, "cache_write_1h": 500_000 },
    }))
    .unwrap();
    submit(&kestrel, vec![sent]).await.unwrap();
    let cost = fold(&kestrel)
        .await
        .unwrap()
        .cost(&Filter(Tags::new()), OCTOBER)
        .unwrap();
    // One million input at 10 and half a million one-hour writes at 20.
    assert_eq!(cost.amount, usd("20.00"));
    assert!(cost.not_priced_models.is_empty());
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_broken_record_stores_nothing(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let backwards = entry(&serde_json::json!({ "ended_at": "2026-10-05T08:00:00Z" })).unwrap();
    assert!(backwards.check().is_err());
    let bad_fraction = entry(&serde_json::json!({
        "splits": [{ "fraction": "0.5", "tags": { "feature": "KD-214" } }]
    }))
    .unwrap();
    assert!(bad_fraction.check().is_err());

    // A tag name the organization has not is refused by the store.
    let guild = entry(&serde_json::json!({ "tags": { "guild": "rust" } })).unwrap();
    let refused = submit(&kestrel, vec![guild]).await;
    assert!(refused.is_err());
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(messages, 0);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_seed_is_the_worked_month_and_loads_twice(pool: PgPool) {
    tokencontroller_server::seed::load(&pool).await.unwrap();
    let count = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM events")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let first = count().await;
    assert!(first > 0);
    tokencontroller_server::seed::load(&pool).await.unwrap();
    assert_eq!(count().await, first, "loading again adds nothing");

    let state = AppState::new(pool.clone(), config(), Arc::new(NoExtension));
    let log = Log::load(&state, tokencontroller_server::seed::ids::ORGANIZATION)
        .await
        .unwrap();
    let fold = log.fold(datetime!(2026-04-01 00:00 UTC)).unwrap();
    let march = DateRange::new(date!(2026 - 03 - 01), date!(2026 - 03 - 31)).unwrap();
    let total = fold.cost(&Filter(Tags::new()), march).unwrap();
    assert_eq!(total.amount, usd("950.00"));
    assert!(total.not_priced_models.is_empty());
    assert!(total.count_errors.is_empty());
    let mut shop = Tags::new();
    shop.insert(TagName::project(), TagValue::new("shop").unwrap());
    assert_eq!(
        fold.cost(&Filter(shop), march).unwrap().amount,
        usd("800.00")
    );
}

/// Hooks a shared service could add: three messages a day.
struct ThreeADay;

impl tokencontroller_server::hooks::ServiceHooks for ThreeADay {
    fn daily_message_limit<'a>(
        &'a self,
        _state: &'a AppState,
        _organization_id: Uuid,
    ) -> tokencontroller_server::hooks::HookFuture<
        'a,
        Option<tokencontroller_server::hooks::DailyMessageLimit>,
    > {
        Box::pin(async {
            Ok(Some(tokencontroller_server::hooks::DailyMessageLimit {
                max: 3,
                message: "This plan takes in 3 messages a day.".to_owned(),
            }))
        })
    }
}

fn too_many(error: &tokencontroller_server::error::ApiError) -> bool {
    error.status() == axum::http::StatusCode::TOO_MANY_REQUESTS
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_daily_message_limit_refuses_the_batch_that_would_pass_it(pool: PgPool) {
    let mut kestrel = kestrel(&pool).await.unwrap();
    kestrel.state = kestrel.state.clone().with_hooks(Arc::new(ThreeADay));
    let at = datetime!(2026-10-05 09:00 UTC);
    let telemetry = |calls: Vec<TelemetryMessage>| {
        store::store_telemetry(&kestrel.state, kestrel.organization_id, calls)
    };

    // Two of three: stored.
    let first = telemetry(vec![call("s1", "m1", at, 10), call("s1", "m2", at, 10)])
        .await
        .unwrap();
    assert_eq!(first.new_messages, 2);

    // Two more would make four: the whole batch is refused, nothing stored.
    let refused = telemetry(vec![call("s1", "m3", at, 10), call("s1", "m4", at, 10)])
        .await
        .unwrap_err();
    assert!(too_many(&refused), "{refused}");
    assert!(
        refused.to_string().contains("3 messages a day"),
        "{refused}"
    );
    assert!(refused.to_string().contains("00:00 UTC"), "{refused}");
    assert_eq!(message_events(&pool, "s1").await.unwrap(), 2);

    // Calls already on record add nothing, so they pass below the limit.
    let again = telemetry(vec![call("s1", "m1", at, 10)]).await.unwrap();
    assert_eq!(again.known_messages, 1);

    // A session record for the same two calls supersedes their telemetry
    // events: the same messages, so they do not count again.
    let record = entry(&serde_json::json!({
        "session_id": "s1",
        "tokens": { "input": 20, "output": 0, "cache_read": 0, "cache_write": 0 },
        "messages": [
            { "message_id": "m1", "at": "2026-10-05T09:00:00Z", "tokens": { "input": 10, "output": 0, "cache_read": 0, "cache_write": 0 } },
            { "message_id": "m2", "at": "2026-10-05T09:00:00Z", "tokens": { "input": 10, "output": 0, "cache_read": 0, "cache_write": 0 } },
        ],
    }))
    .unwrap()
    .check()
    .unwrap();
    store::store_entries(
        &kestrel.state,
        kestrel.organization_id,
        &kestrel.mara,
        vec![record],
    )
    .await
    .unwrap();

    // One more fills the day; after that even a token entry is refused.
    telemetry(vec![call("s1", "m3", at, 10)]).await.unwrap();
    let full = telemetry(vec![call("s1", "m4", at, 10)]).await.unwrap_err();
    assert!(too_many(&full), "{full}");
    let entry = entry(&serde_json::json!({ "local_id": "desk:1" }))
        .unwrap()
        .check()
        .unwrap();
    let refused_entry = store::store_entries(
        &kestrel.state,
        kestrel.organization_id,
        &kestrel.mara,
        vec![entry],
    )
    .await
    .unwrap_err();
    assert!(too_many(&refused_entry), "{refused_entry}");

    // Messages recorded on an earlier day do not count against today.
    sqlx::query(
        "UPDATE events SET recorded_at = recorded_at - interval '1 day' WHERE kind = 'message'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let next_day = telemetry(vec![call("s1", "m4", at, 10)]).await.unwrap();
    assert_eq!(next_day.new_messages, 1);
    assert_eq!(message_events(&pool, "s1").await.unwrap(), 4);

    // The open build has no limit.
    let open = AppState::new(pool.clone(), config(), Arc::new(NoExtension));
    let calls = (5..10)
        .map(|n| call("s1", &format!("m{n}"), at, 10))
        .collect();
    let stored = store::store_telemetry(&open, kestrel.organization_id, calls)
        .await
        .unwrap();
    assert_eq!(stored.new_messages, 5);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn what_a_reread_adds_from_an_earlier_record_leaves_todays_limit_alone(pool: PgPool) {
    let mut kestrel = kestrel(&pool).await.unwrap();
    kestrel.state = kestrel.state.clone().with_hooks(Arc::new(ThreeADay));
    let at = datetime!(2026-10-05 09:00 UTC);
    sqlx::query(
        "INSERT INTO received_records (id, organization_id, endpoint, content_type, body, bytes, received_at, delete_after)
         VALUES ('rcv_yesterday', $1, 'otlp-logs', 'application/json', '\\x7b7d', 2, now() - interval '1 day', now() + interval '399 days')",
    )
    .bind(kestrel.organization_id)
    .execute(&pool)
    .await
    .unwrap();
    // Five calls read again from yesterday's record: more than the limit,
    // and none of them counts against today.
    let reread = store::store_received_telemetry(
        &kestrel.state,
        kestrel.organization_id,
        store::Telemetry {
            messages: (1..=5)
                .map(|n| call("s9", &format!("m{n}"), at, 10))
                .collect(),
            received: Some("rcv_yesterday".to_owned()),
            reread: true,
            ..store::Telemetry::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(reread.new_messages, 5);
    let live = store::store_telemetry(
        &kestrel.state,
        kestrel.organization_id,
        vec![call("s9", "m6", at, 10), call("s9", "m7", at, 10)],
    )
    .await
    .unwrap();
    assert_eq!(live.new_messages, 2);
}

/// A server reads an organization's log whole once, then only the rows
/// added since, also rows another server wrote, and hands out the same
/// list while nothing changed.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_kept_log_reads_only_the_rows_added_since(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let logs = &kestrel.state.logs;
    let first = Log::load(&kestrel.state, kestrel.organization_id)
        .await
        .unwrap();
    assert_eq!((logs.whole_reads(), logs.tail_reads()), (1, 0));
    let again = Log::load(&kestrel.state, kestrel.organization_id)
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&first.events, &again.events));
    assert_eq!((logs.whole_reads(), logs.tail_reads()), (1, 1));

    // Another server records telemetry; this one sees it on its next load.
    let other = AppState::new(pool.clone(), config(), Arc::new(NoExtension));
    let calls = vec![call(
        "s1",
        "msg_1",
        datetime!(2026-10-05 09:00 UTC),
        1_000_000,
    )];
    store::store_telemetry(&other, kestrel.organization_id, calls)
        .await
        .unwrap();
    let after = Log::load(&kestrel.state, kestrel.organization_id)
        .await
        .unwrap();
    assert_eq!(
        after.events.len(),
        first.events.len().checked_add(1).unwrap()
    );
    assert_eq!((logs.whole_reads(), logs.tail_reads()), (1, 2));
    let fold = after.fold(datetime!(2027-01-01 00:00 UTC)).unwrap();
    let cost = fold.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    assert_eq!(cost.amount, usd("10.00"));
    // Telemetry checked the new call without the log's messages.
    assert_eq!(other.logs.whole_reads(), 1);
    assert_eq!(
        Log::load_reference(&other, kestrel.organization_id)
            .await
            .unwrap()
            .events
            .iter()
            .filter(|event| matches!(event.record, Record::Message(_) | Record::Activity(_)))
            .count(),
        0
    );
}

/// The memory a log takes is bounded: requests that need it at once share
/// one read, the activities stay in the database, and a log nobody asked
/// for in a while is let go of.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_log_is_read_once_and_let_go_of(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO events (organization_id, id, recorded_at, kind, payload)
         VALUES ($1, 'act_1', now(), 'activity', $2)",
    )
    .bind(kestrel.organization_id)
    .bind(serde_json::json!({"activity": {
        "kind": "claude_code.tool_result", "person": "mara@kestrel.example",
        "at": "2026-10-05T09:00:00Z", "agent_harness": "claude-code"
    }}))
    .execute(&pool)
    .await
    .unwrap();
    let logs = &kestrel.state.logs;
    let mut requests = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let state = kestrel.state.clone();
        let organization_id = kestrel.organization_id;
        requests.spawn(async move {
            Log::load(&state, organization_id)
                .await
                .map(|log| log.events)
                .map_err(|error| error.to_string())
        });
    }
    let mut lists = Vec::new();
    while let Some(list) = requests.join_next().await {
        lists.push(list.unwrap().unwrap());
    }
    assert_eq!(logs.whole_reads(), 1);
    let first = lists.first().unwrap();
    assert!(lists.iter().all(|list| Arc::ptr_eq(list, first)));
    assert!(
        first
            .iter()
            .all(|event| !matches!(event.record, Record::Activity(_)))
    );

    let now = std::time::Instant::now();
    logs.let_go_of_old(now);
    assert_eq!(logs.kept(), 1);
    logs.let_go_of_old(now.checked_add(WHOLE_READ_EVERY).unwrap());
    assert_eq!(logs.kept(), 0);
    Log::load(&kestrel.state, kestrel.organization_id)
        .await
        .unwrap();
    assert_eq!(logs.whole_reads(), 2);
}

/// A managed price that changes reaches a log the server kept.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_changed_managed_price_reaches_a_kept_log(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    record(
        &kestrel,
        vec![call(
            "s1",
            "msg_1",
            datetime!(2026-10-05 09:00 UTC),
            1_000_000,
        )],
    )
    .await
    .unwrap();
    let before = fold(&kestrel).await.unwrap();
    let cost = before.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    assert_eq!(cost.amount, usd("10.00"));
    price_table::store_managed(
        &pool,
        &[price("claude-sonnet-5", TokenKind::INPUT, "20").unwrap()],
    )
    .await
    .unwrap();
    let after = fold(&kestrel).await.unwrap();
    let cost = after.cost(&Filter(Tags::new()), OCTOBER).unwrap();
    assert_eq!(cost.amount, usd("20.00"));
    assert_eq!(
        kestrel.state.logs.whole_reads(),
        2,
        "the log and its reference part"
    );
}

/// A Claude Code session seen by telemetry and then submitted with `tc`:
/// the file names no provider, so telemetry's is kept, and the title and
/// summary calls only telemetry sees, on no person, follow the session to
/// its person and its feature (ADR 0049).
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn side_calls_follow_the_submitted_session_and_the_provider_is_kept(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let nobody = |id: &str, minute: u8| {
        let mut side = call(
            "s9",
            id,
            datetime!(2026-10-05 09:00 UTC)
                .replace_minute(minute)
                .unwrap(),
            10,
        );
        side.person_ids = Vec::new();
        side.attributes.insert(
            "query_source".to_owned(),
            "plugin_model_complete".to_owned(),
        );
        side
    };
    let mut main = call("s9", "req_1", datetime!(2026-10-05 09:01 UTC), 30);
    main.person_ids = Vec::new();
    main.attributes
        .insert("anthropic.provider".to_owned(), "firstParty".to_owned());
    record(
        &kestrel,
        vec![nobody("title", 0), main, nobody("summary", 2)],
    )
    .await
    .unwrap();
    let sent = entry(&serde_json::json!({
        "session_id": "s9",
        "tokens": { "input": 30, "output": 0, "cache_read": 0, "cache_write": 0 },
        "signals": { "branch": "KD-214-login" },
        "messages": [
            { "message_id": "req_1", "at": "2026-10-05T09:01:00Z",
              "tokens": { "input": 30, "output": 0, "cache_read": 0, "cache_write": 0 } },
        ],
    }))
    .unwrap();
    submit(&kestrel, vec![sent]).await.unwrap();
    let fold = fold(&kestrel).await.unwrap();
    let session: Vec<&tokencontroller_core::Message> = fold
        .messages()
        .map(|message| &message.value)
        .filter(|message| message.session_id.as_str() == "s9")
        .collect();
    assert_eq!(session.len(), 3);
    let main = session
        .iter()
        .find(|message| message.message_id.as_str() == "req_1")
        .unwrap();
    assert_eq!(main.model.provider.as_deref(), Some("anthropic"));
    assert_eq!(
        main.signals
            .resource
            .get("anthropic.provider")
            .map(String::as_str),
        Some("firstParty")
    );
    assert!(session.iter().all(|message| message.person == kestrel.mara));
    let lines: Vec<&tokencontroller_core::state::Line> = fold
        .lines()
        .iter()
        .filter(|line| line.session_id.as_str() == "s9")
        .collect();
    assert_eq!(lines.len(), 3);
    assert!(
        lines
            .iter()
            .all(|line| line.assigned.get_str("feature").map(TagValue::as_str) == Some("KD-214")),
        "{lines:?}"
    );
}
