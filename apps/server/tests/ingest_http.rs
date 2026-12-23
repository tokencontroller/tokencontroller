//! Ingest over HTTP, against a real Postgres database: the token entries
//! endpoint with each kind of token, CSV import and the OpenTelemetry
//! receiver with a recorded Claude Code export. Every message lands in the
//! event log and the answer carries the cost the fold gives it.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokencontroller_core::Extension;
use tokencontroller_core::extension::TelemetryBatch;
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router};
use tower::ServiceExt as _;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

/// The secret key of this test run: made once, never written down.
fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}
const CLAUDE_CODE_LOGS: &str = include_str!("fixtures/otlp/claude_code_logs.json");
/// A body Claude Code 2.1.305 really sent, recorded by the agent harness
/// (`scripts/agent-harness`), scrubbed of names and ids.
const CLAUDE_CODE_RECORDED_LOGS: &str =
    include_str!("fixtures/otlp/recorded/claude-code-2.1.305-logs-4.json");

/// Counts the telemetry batches handed to the extension.
#[derive(Debug, Default)]
struct Forwarder {
    batches: AtomicUsize,
}

impl Extension for Forwarder {
    fn forward_telemetry(&self, batch: &TelemetryBatch<'_>) {
        if !batch.body.is_empty() {
            self.batches.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn config() -> Config {
    Config {
        database_url: "postgres://unused".to_owned(),
        public_url: "http://localhost:8080".to_owned(),
        secret_key: key().to_owned(),
        smtp_url: None,
        smtp_from: None,
        price_table: None,
        rates_refresh: false,
        classifier: None,
    }
}

struct Kestrel {
    app: Router,
    state: AppState,
    forwarder: Arc<Forwarder>,
    organization_id: Uuid,
    session: String,
    service: String,
    organization_token: String,
}

async fn kestrel(pool: &PgPool) -> TestResult<Kestrel> {
    let forwarder = Arc::new(Forwarder::default());
    let state = AppState::new(pool.clone(), config(), forwarder.clone());
    let app = router(state.clone());
    let mut conn = pool.acquire().await?;
    let created = tokencontroller_server::organizations::create(
        &mut conn,
        "Kestrel Digital",
        "ana.silva@acme.example",
    )
    .await
    .map_err(|error| error.to_string())?;
    let session = secret::generate(secret::SESSION, key())?;
    sqlx::query("INSERT INTO sessions (token_hash, person_id, client, expires_at) VALUES ($1, $2, 'browser', now() + interval '1 day')")
        .bind(&session.hash)
        .bind(created.person_id)
        .execute(pool)
        .await?;
    let token = |prefix: &str, kind: &str| -> TestResult<(String, Vec<u8>, String)> {
        let secret = secret::generate(prefix, key())?;
        Ok((secret.token.clone(), secret.hash, kind.to_owned()))
    };
    let mut tokens = Vec::new();
    for (prefix, kind) in [
        (secret::SERVICE, "service"),
        (secret::ORGANIZATION, "organization"),
    ] {
        let (plain, hash, kind) = token(prefix, kind)?;
        sqlx::query("INSERT INTO api_tokens (organization_id, kind, name, person_id, token_hash, shown_prefix) VALUES ($1, $2, 'test', $3, $4, 'tc_')")
            .bind(created.organization_id)
            .bind(&kind)
            .bind(created.person_id)
            .bind(&hash)
            .execute(pool)
            .await?;
        tokens.push(plain);
    }
    let organization_token = tokens.pop().ok_or("no organization token")?;
    let service = tokens.pop().ok_or("no service token")?;
    Ok(Kestrel {
        app,
        state,
        forwarder,
        organization_id: created.organization_id,
        session: session.token,
        service,
        organization_token,
    })
}

struct Answer {
    status: StatusCode,
    content_type: String,
    json: Value,
}

async fn send(
    app: &Router,
    path: &str,
    token: &str,
    content_type: &str,
    body: Vec<u8>,
    gzip: bool,
) -> TestResult<Answer> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, content_type);
    request = if token.starts_with(secret::SESSION) {
        request.header(header::COOKIE, format!("tc_session={token}"))
    } else {
        request.header(header::AUTHORIZATION, format!("Bearer {token}"))
    };
    let body = if gzip {
        request = request.header(header::CONTENT_ENCODING, "gzip");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&body)?;
        encoder.finish()?
    } else {
        body
    };
    let response = app.clone().oneshot(request.body(Body::from(body))?).await?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok(Answer {
        status,
        content_type,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    })
}

fn support_entry() -> Value {
    json!({
        "agent_harness": "support-desk",
        "agent_name": "email answers",
        "model": "claude-sonnet-5",
        "started_at": "2026-09-18T09:12:00Z",
        "ended_at": "2026-09-18T09:14:10Z",
        "provider": "anthropic",
        "tokens": { "input": 4120, "output": 610, "cache_read": 18200, "cache_write": 0 },
        "reported_cost": 0.031,
        "summary": "Answered refund question for order 1182",
        "facts": { "turns": 3, "tool_calls": 1, "result": "done" },
        "project": "support",
        "feature": "refunds",
        "signals": { "branch": "main", "repository": "acme/support" },
        "local_id": "support-desk:1182"
    })
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_service_token_reports_token_entries_and_a_local_id_counts_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let body = serde_json::to_vec(&support_entry()).unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["session_id"], "support-desk:1182");
    assert_eq!(answer.json["messages"], 1);
    assert_eq!(answer.json["currency"], "USD");
    assert_eq!(answer.json["label"], "direct");
    // The open edition ships without prices: not priced yet, never zero.
    assert_eq!(answer.json["cost"], Value::Null, "{}", answer.json);
    assert_eq!(answer.json["not_priced_yet"], 1, "{}", answer.json);
    // No values on record yet, so both tags come back as unknown.
    assert_eq!(
        answer.json["unknown_tags"],
        json!(["feature: refunds", "project: support"])
    );

    // A list gets a list back.
    let body = serde_json::to_vec(&json!([support_entry()])).unwrap();
    let again = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(again.status, StatusCode::CREATED);
    assert_eq!(again.json[0]["session_id"], answer.json["session_id"]);
    let messages: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(messages, 1, "the same local id adds nothing");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_session_record_with_a_split_answers_the_largest_part(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let entry = json!({
        "agent_harness": "claude-code",
        "model": "claude-sonnet-5",
        "started_at": "2026-09-18T09:12:00Z",
        "ended_at": "2026-09-18T09:40:00Z",
        "tokens": { "input": 40000, "output": 6000, "cache_read": 0, "cache_write": 0 },
        "session_id": "sess-1",
        "messages": [
            { "message_id": "m1", "at": "2026-09-18T09:13:00Z",
              "tokens": { "input": 30000, "output": 4000, "cache_read": 0, "cache_write": 0 } },
            { "message_id": "m2", "at": "2026-09-18T09:30:00Z",
              "tokens": { "input": 10000, "output": 2000, "cache_read": 0, "cache_write": 0 } }
        ],
        "splits": [
            { "fraction": "0.6", "tags": { "feature": "KD-1" } },
            { "fraction": 0.4, "tags": { "feature": "KD-2" } }
        ]
    });
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        serde_json::to_vec(&entry).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["session_id"], "sess-1");
    assert_eq!(answer.json["messages"], 2);
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM events WHERE organization_id = $1 AND kind <> 'grant' ORDER BY recorded_at, id",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kinds, ["message", "message", "split"]);

    // Fractions that do not sum to one are refused.
    let mut broken = entry.clone();
    broken["splits"][1]["fraction"] = json!(0.5);
    let refused = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        serde_json::to_vec(&broken).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_signed_in_person_reports_their_own_and_the_organization_token_cannot(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let body = serde_json::to_vec(&support_entry()).unwrap();
    let manual = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.session,
        "application/json",
        body.clone(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(manual.status, StatusCode::CREATED, "{}", manual.json);
    let person: Option<String> = sqlx::query_scalar(
        "SELECT payload->'message'->>'person' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(person.as_deref(), Some("ana.silva@acme.example"));

    let refused = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.organization_token,
        "application/json",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_broken_token_entry_is_refused_with_its_problem(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut entry = support_entry();
    entry["ended_at"] = json!("2026-09-18T09:00:00Z");
    let body = serde_json::to_vec(&entry).unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .contains("ended_at"),
        "{}",
        answer.json
    );

    // In a list, the problem names the entry.
    let body = serde_json::to_vec(&json!([support_entry(), entry])).unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .contains("token entry 1")
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn claude_code_telemetry_builds_a_token_entry_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    for gzip in [false, true] {
        let answer = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            CLAUDE_CODE_LOGS.as_bytes().to_vec(),
            gzip,
        )
        .await
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.content_type, "application/json");
        // Nothing is refused: content text is removed and the rest counted.
        assert_eq!(
            answer.json["partialSuccess"]["rejectedLogRecords"],
            json!(0)
        );
    }
    assert_eq!(kestrel.forwarder.batches.load(Ordering::SeqCst), 2);

    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT payload->'message'->>'session_id', payload->'message'->>'message_id', payload->'message'->>'agent_harness'
         FROM events WHERE organization_id = $1 AND kind = 'message' ORDER BY id",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows.len(),
        2,
        "two model calls, counted once each: {rows:?}"
    );
    assert!(rows.iter().all(|row| row.0 == rows[0].0), "one session");
    assert!(rows.iter().all(|row| row.2 == "claude-code"), "{rows:?}");
    let known: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM message_events WHERE organization_id = $1")
            .bind(kestrel.organization_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(known, 2);
}

/// Both routes for one Claude Code call: telemetry names it by its API
/// request id, and so does `tc` when it submits the session file (ADR
/// 0018). The call is one record, counted once; the submit's copy
/// supersedes telemetry's and adds what telemetry cannot see.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_claude_code_call_seen_by_telemetry_and_a_submit_counts_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        CLAUDE_CODE_RECORDED_LOGS.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json);

    // The same call as tc reads it from the session file: the line's
    // `requestId` is the message id, its `message.id` (msg_…) is not sent.
    let entry = json!({
        "agent_harness": "claude-code",
        "model": "claude-sonnet-5-5",
        "started_at": "2026-10-20T23:03:19Z",
        "ended_at": "2026-10-20T23:03:21Z",
        "tokens": { "input": 2, "output": 4, "cache_read": 33951, "cache_write": 8704 },
        "session_id": "11111111-1111-4111-8111-111111111111",
        "summary": "Answer one word",
        "signals": { "branch": "main" },
        "messages": [
            { "message_id": "req_011CgEKjfPEArBszP2QK2fqu", "at": "2026-10-20T23:03:19.610Z",
              "tokens": { "input": 2, "output": 4, "cache_read": 33951, "cache_write": 8704 },
              "reported_cost": "0.0382551" }
        ],
        "local_id": "claude-code:11111111-1111-4111-8111-111111111111"
    });
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        serde_json::to_vec(&entry).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["messages"], 1);

    // Two events in the log, append-only; the later one supersedes the
    // earlier, so one counts.
    let rows: Vec<(String, Option<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT id, supersedes, payload->'message'->>'message_id',
                payload->'message'->'session'->>'summary'
         FROM events WHERE organization_id = $1 AND kind = 'message' ORDER BY recorded_at",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows.iter()
            .all(|row| row.2 == "req_011CgEKjfPEArBszP2QK2fqu"),
        "{rows:?}"
    );
    assert_eq!(rows[0].1, None, "telemetry came first");
    assert_eq!(
        rows[1].1.as_deref(),
        Some(rows[0].0.as_str()),
        "the submit supersedes it"
    );
    assert_eq!(
        rows[1].3.as_deref(),
        Some("Answer one word"),
        "and adds the summary"
    );
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events e WHERE organization_id = $1 AND kind = 'message'
           AND NOT EXISTS (SELECT 1 FROM events s WHERE s.organization_id = e.organization_id AND s.supersedes = e.id)",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live, 1, "one call, counted once");

    // Telemetry again, as a retried export: the call is known, nothing new.
    let again = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        CLAUDE_CODE_RECORDED_LOGS.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(again.status, StatusCode::OK);
    let all: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(all, 2);
}

/// A Gemini CLI response with default settings: the response text sits
/// next to the token counts.
fn gemini_export() -> Value {
    let text = |key: &str, value: &str| json!({ "key": key, "value": { "stringValue": value } });
    let int = |key: &str, value: i64| json!({ "key": key, "value": { "intValue": value } });
    json!({ "resourceLogs": [{
        "resource": { "attributes": [text("service.name", "gemini-cli")] },
        "scopeLogs": [{ "scope": { "name": "gemini-cli" }, "logRecords": [{
            "timeUnixNano": "1791199800250000000",
            "body": { "stringValue": "API response from gemini-2.5-pro. Status: 200. Duration: 2310ms." },
            "attributes": [
                text("event.name", "gemini_cli.api_response"),
                text("session.id", "c0ffee00-1111-4222-8333-444455556666"),
                text("model", "gemini-2.5-pro"),
                int("input_token_count", 9000),
                int("output_token_count", 420),
                text("response_text", "Fixed the build."),
            ],
        }] }],
    }] })
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn gemini_cli_with_prompt_logging_off_gets_no_warning(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // With logPrompts off, Gemini CLI still sends a tool call's arguments.
    // They are removed all the same, but no setting stops them, so the
    // answer asks nothing of the sender.
    let mut export = gemini_export();
    let record = &mut export["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
    let attributes = record["attributes"].as_array_mut().unwrap();
    attributes.retain(|attribute| attribute["key"] != "response_text");
    attributes.push(json!({ "key": "function_args", "value": { "stringValue": "{\"path\": \"src/main.rs\"}" } }));
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&export).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    assert!(
        answer.json.get("partialSuccess").is_none_or(Value::is_null),
        "{}",
        answer.json
    );
    let payload: String = sqlx::query_scalar(
        "SELECT payload::text FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!payload.contains("src/main.rs"), "{payload}");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn gemini_cli_with_default_settings_is_counted_without_its_text(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // Gemini CLI logs prompts by default, so its response event carries the
    // response text next to the token counts.
    let export = gemini_export();
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&export).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    // Nothing rejected, and a warning to turn prompt logging off.
    let partial = &answer.json["partialSuccess"];
    assert_eq!(partial["rejectedLogRecords"], json!(0));
    assert!(
        partial["errorMessage"]
            .as_str()
            .unwrap()
            .contains("1 records carried prompts or responses")
    );

    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT payload->'message'->'tokens'->>'input', payload::text
         FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, "9000");
    assert!(rows[0].1.contains("\"output\": 420"), "{rows:?}");
    assert!(!rows[0].1.contains("Fixed the build"), "{rows:?}");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_receiver_takes_only_the_organization_token_and_known_formats(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let body = CLAUDE_CODE_LOGS.as_bytes().to_vec();
    let service = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.service,
        "application/json",
        body.clone(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(service.status, StatusCode::FORBIDDEN);
    let unknown = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "text/plain",
        body,
        false,
    )
    .await
    .unwrap();
    assert_eq!(unknown.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let metrics = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/metrics",
        &kestrel.organization_token,
        "application/json",
        include_bytes!("fixtures/otlp/claude_code_metrics.json").to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(metrics.status, StatusCode::OK);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'message'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "metrics are not counted");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_csv_file_is_previewed_then_imported_as_messages(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let good = "agent_harness,model,started_at,ended_at,tokens.input,tokens.output,tokens.cache_read,tokens.cache_write,reported_cost,summary,feature,signals.branch\n\
                claude-code,claude-sonnet-5,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,41200,6100,0,0,0.42,Fixed the cart total,KD-214,main\n";
    let bad = format!(
        "{good}claude-code,claude-sonnet-5,2026-09-18T10:00:00Z,2026-09-18T09:00:00Z,1,1,0,0,,,,\n"
    );

    let preview = send(
        &kestrel.app,
        "/api/v1/token-entries/csv/preview",
        &kestrel.session,
        "text/csv",
        bad.clone().into_bytes(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.json);
    assert_eq!(preview.json["ready"], 1);
    assert_eq!(preview.json["problems"][0]["line"], 3);

    let refused = send(
        &kestrel.app,
        "/api/v1/token-entries/csv",
        &kestrel.session,
        "text/csv",
        bad.into_bytes(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);

    let imported = send(
        &kestrel.app,
        "/api/v1/token-entries/csv",
        &kestrel.session,
        "text/csv",
        good.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(imported.status, StatusCode::CREATED, "{}", imported.json);
    assert_eq!(imported.json["token_entries"][0]["messages"], 1);
    assert_eq!(
        imported.json["token_entries"][0]["unknown_tags"],
        json!(["feature: KD-214"])
    );
}

/// A call with the browser session, answering the status and the JSON.
async fn call(
    app: &Router,
    method: Method,
    path: &str,
    session: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("tc_session={session}"));
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&json)?)
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(request.body(body)?).await?;
    let status = response.status();
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// The received records of an organization: id, endpoint, whether content
/// text was kept, and the body as text.
async fn received(
    pool: &PgPool,
    organization_id: Uuid,
) -> TestResult<Vec<(String, String, bool, String)>> {
    Ok(sqlx::query_as(
        "SELECT id, endpoint, content_kept, encode(body, 'escape') FROM received_records
         WHERE organization_id = $1 ORDER BY received_at, id",
    )
    .bind(organization_id)
    .fetch_all(pool)
    .await?)
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn what_arrives_is_stored_first_and_without_content_text_by_default(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&gemini_export()).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    let records = received(&pool, kestrel.organization_id).await.unwrap();
    assert_eq!(records.len(), 1, "{records:?}");
    let (id, endpoint, kept, body) = &records[0];
    assert!(id.starts_with("rcv_"), "{id}");
    assert_eq!(endpoint, "otlp-logs");
    assert!(!kept);
    // The record is stored without the text, as protobuf.
    assert!(!body.contains("Fixed the build"));
    assert!(body.contains("input_token_count"));
    // The message points back to the record it was read from.
    let pointers: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT payload->'message'->>'received' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(pointers, vec![Some(id.clone())]);

    // An org manager sees the record, then deletes it.
    let (status, list) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/received-records",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list[0]["id"], json!(id));
    assert_eq!(list[0]["endpoint"], json!("otlp-logs"));
    assert_eq!(list[0]["content_kept"], json!(false));
    assert!(list[0]["bytes"].as_i64().unwrap() > list[0]["stored_bytes"].as_i64().unwrap());
    let path = format!("/api/v1/received-records/{id}");
    let (status, _) = call(&kestrel.app, Method::DELETE, &path, &kestrel.session, None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&kestrel.app, Method::DELETE, &path, &kestrel.session, None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        received(&pool, kestrel.organization_id)
            .await
            .unwrap()
            .is_empty()
    );
    // The message stays: deleting what arrived deletes no figure.
    let messages: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(messages, 1);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_organization_that_keeps_content_text_finds_it_in_the_received_record(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, organization) = call(
        &kestrel.app,
        Method::PATCH,
        "/api/v1/organization",
        &kestrel.session,
        Some(json!({"keep_content_text": true})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{organization}");
    assert_eq!(organization["keep_content_text"], json!(true));
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&gemini_export()).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    // No warning: the organization asked for the text.
    assert!(
        answer.json["partialSuccess"]["errorMessage"].is_null()
            || answer.json["partialSuccess"]["errorMessage"] == json!(""),
        "{}",
        answer.json
    );
    let records = received(&pool, kestrel.organization_id).await.unwrap();
    assert_eq!(records.len(), 1);
    assert!(records[0].2);
    assert!(records[0].3.contains("Fixed the build"));
    // The log still holds no content text.
    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT payload::text FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(logged.len(), 1);
    assert!(!logged[0].contains("Fixed the build"));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_records_that_are_not_model_calls_become_activities_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let activities = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM events WHERE organization_id = $1 AND kind = 'activity'",
        )
        .bind(kestrel.organization_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let mut counts = Vec::new();
    for _ in 0..2 {
        let answer = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            CLAUDE_CODE_LOGS.as_bytes().to_vec(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
        counts.push(activities().await);
    }
    assert!(counts[0] > 0, "{counts:?}");
    // The same export sent again adds no activity, but is received again.
    assert_eq!(counts[0], counts[1]);
    assert_eq!(
        received(&pool, kestrel.organization_id)
            .await
            .unwrap()
            .len(),
        2
    );
    // Each activity points back to a received record and holds no text.
    let rows: Vec<(Option<String>, String)> = sqlx::query_as(
        "SELECT payload->'activity'->>'received', payload::text FROM events
         WHERE organization_id = $1 AND kind = 'activity'",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    for (pointer, payload) in rows {
        assert!(
            pointer.is_some_and(|id| id.starts_with("rcv_")),
            "{payload}"
        );
    }
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn token_entries_take_every_known_token_kind_and_any_signal_and_keep_what_arrived(
    pool: PgPool,
) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut entry = support_entry();
    entry["tokens"]["cache_write_12h"] = json!(250);
    entry["signals"]["queue"] = json!("refunds-eu");
    entry["signals"]["prompt"] = json!("Customer wrote: where is my money");
    let answer = send(
        &kestrel.app,
        "/api/v1/token-entries",
        &kestrel.service,
        "application/json",
        serde_json::to_vec(&entry).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert!(answer.status.is_success(), "{}", answer.json);
    let records = received(&pool, kestrel.organization_id).await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].1, "token-entries");
    assert!(records[0].3.contains("refunds-eu"));
    assert!(!records[0].3.contains("where is my money"));
    let payload: Value = sqlx::query_scalar(
        "SELECT payload->'message' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload["tokens"]["cache_write_12h"], json!(250));
    assert_eq!(payload["received"], json!(records[0].0));
    assert!(payload.to_string().contains("refunds-eu"), "{payload}");
    assert!(
        !payload.to_string().contains("where is my money"),
        "{payload}"
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reread_adds_what_an_older_reader_passed_over_once(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // A record stored with nothing read from it, as by an older reader.
    sqlx::query(
        "INSERT INTO received_records (id, organization_id, endpoint, received_by, content_type, body, bytes, delete_after)
         VALUES ('rcv_old', $1, 'otlp-logs', 'ana.silva@acme.example', 'application/json', $2, $3, now() + interval '400 days')",
    )
    .bind(kestrel.organization_id)
    .bind(CLAUDE_CODE_LOGS.as_bytes())
    .bind(i64::try_from(CLAUDE_CODE_LOGS.len()).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let state = AppState::new(pool.clone(), config(), kestrel.forwarder.clone());
    let first = tokencontroller_server::ingest::received::reread(&state, kestrel.organization_id)
        .await
        .unwrap();
    assert_eq!(first.records, 1);
    assert!(first.messages > 0, "{first:?}");
    assert!(first.activities > 0, "{first:?}");
    let pointers: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT payload->'message'->>'received' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        pointers.iter().all(|id| id.as_deref() == Some("rcv_old")),
        "{pointers:?}"
    );
    // Read again, it finds everything on record already.
    let second = tokencontroller_server::ingest::received::reread(&state, kestrel.organization_id)
        .await
        .unwrap();
    assert_eq!(
        (second.records, second.messages, second.activities),
        (1, 0, 0)
    );
    let runs: Vec<(String, i64, bool)> = sqlx::query_as(
        "SELECT reader_version, messages, finished_at IS NOT NULL FROM received_rereads
         WHERE organization_id = $1 ORDER BY started_at",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].1, first.messages);
    assert!(runs.iter().all(|run| run.2 && !run.0.is_empty()));
}

/// What an administrator does for agents that send no email: an org
/// manager adds the address an agent reports as one of the member's other
/// ids, and `OTEL_RESOURCE_ATTRIBUTES` may carry `user.email`. A `team` it
/// carries too is ignored: a person's team is what the organization
/// recorded for them.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_lands_on_the_member_an_other_id_names_and_never_on_a_team_it_sends(
    pool: PgPool,
) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, _) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/attributes/team/values",
        &kestrel.session,
        Some(json!({"key": "web"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED);
    let ana: Uuid = sqlx::query_scalar("SELECT id FROM people WHERE organization_id = $1")
        .bind(kestrel.organization_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, member) = call(
        &kestrel.app,
        Method::PATCH,
        &format!("/api/v1/members/{ana}"),
        &kestrel.session,
        Some(json!({"other_ids": ["ana@home.example"]})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{member}");

    let text = |key: &str, value: &str| json!({ "key": key, "value": { "stringValue": value } });
    let mut export = gemini_export();
    export["resourceLogs"][0]["resource"]["attributes"] = json!([
        text("service.name", "gemini-cli"),
        text("user.email", "Ana@Home.example"),
        text("team", "web"),
    ]);
    let mut nobodys = gemini_export();
    nobodys["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["attributes"][1] =
        text("session.id", "another-session");
    for body in [export, nobodys] {
        let answer = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            serde_json::to_vec(&body).unwrap(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
    }

    let rows: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT payload->'message'->>'session_id', payload->'message'->>'person',
                payload->'message'->'tags'->>'team', payload->'message'->'signals'->'resource'->>'team'
         FROM events WHERE organization_id = $1 AND kind = 'message' ORDER BY 1",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "another-session".to_owned(),
                "no person".to_owned(),
                None,
                None
            ),
            (
                "c0ffee00-1111-4222-8333-444455556666".to_owned(),
                "ana.silva@acme.example".to_owned(),
                None,
                Some("web".to_owned()),
            ),
        ]
    );
}

/// A Gemini export in its own session, with the resource attributes given.
fn export_with(session: &str, resource: &[(&str, &str)]) -> Value {
    let text = |key: &str, value: &str| json!({ "key": key, "value": { "stringValue": value } });
    let mut export = gemini_export();
    let mut attributes = vec![text("service.name", "gemini-cli")];
    attributes.extend(resource.iter().map(|(key, value)| text(key, value)));
    if let Some(slot) = export.pointer_mut("/resourceLogs/0/resource/attributes") {
        *slot = json!(attributes);
    }
    if let Some(slot) = export.pointer_mut("/resourceLogs/0/scopeLogs/0/logRecords/0/attributes/1")
    {
        *slot = text("session.id", session);
    }
    export
}

/// The person of each message in force, by session.
async fn people_by_session(
    pool: &PgPool,
    organization_id: Uuid,
) -> TestResult<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT payload->'message'->>'session_id', payload->'message'->>'person'
         FROM events e
         WHERE organization_id = $1 AND kind = 'message'
           AND NOT EXISTS (SELECT 1 FROM events later WHERE later.organization_id = e.organization_id AND later.supersedes = e.id)
         ORDER BY 1",
    )
    .bind(organization_id)
    .fetch_all(pool)
    .await?)
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn telemetry_with_no_id_shows_by_agent_and_machine(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // Gemini on an API key names nobody: once from a named machine, once not.
    for body in [
        export_with("s-vm", &[("host.name", "vm")]),
        export_with("s-plain", &[]),
    ] {
        let sent = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            serde_json::to_vec(&body).unwrap(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(sent.status, StatusCode::OK);
    }
    let (status, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{people}");
    assert_eq!(people["no_person_messages"], 2);
    assert_eq!(people["no_person"], json!([]));
    let groups: Vec<(&str, Value, u64, u64)> = people["no_id"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| {
            (
                group["agent"].as_str().unwrap(),
                group["host"].clone(),
                group["messages"].as_u64().unwrap(),
                group["sessions"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [
            ("gemini-cli", Value::Null, 1, 1),
            ("gemini-cli", json!("vm"), 1, 1)
        ]
    );
    assert!(people["no_id"][0]["cost"].is_string());
    assert!(people["no_id"][0]["last_at"].is_string());
    assert_eq!(people["currency"], "USD");
    // In a euro organization the costs are in euros at the rate of their
    // month's last day, as that month's report shows them (today's while
    // the month runs), never dollars under a euro heading.
    sqlx::query("UPDATE organizations SET reporting_currency = 'EUR' WHERE id = $1")
        .bind(kestrel.organization_id)
        .execute(&pool)
        .await
        .unwrap();
    // The messages are from October: October's last rate counts.
    sqlx::query("INSERT INTO exchange_rates (day, currency, per_euro_nanos) VALUES ('2026-10-30', 'USD', 1250000000)")
        .execute(&pool)
        .await
        .unwrap();
    let (_, euros) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(euros["currency"], "EUR", "{euros}");
    assert_eq!(euros["no_person_messages"], 2);
    // The service converts the unrounded cost; converting the rounded
    // dollars here may differ by a cent at most.
    let usd = tokencontroller_core::Currency::USD;
    let eur = tokencontroller_core::Currency::new("EUR").unwrap();
    let dollars =
        tokencontroller_core::Money::parse(people["no_person_cost"].as_str().unwrap(), usd)
            .unwrap();
    let expected = tokencontroller_core::ExchangeRate::new(usd, eur, "0.8")
        .unwrap()
        .convert(dollars)
        .unwrap();
    let converted =
        tokencontroller_core::Money::parse(euros["no_person_cost"].as_str().unwrap(), eur).unwrap();
    let gap = expected.checked_sub(converted).unwrap().nanos().abs();
    assert!(gap <= 10_000_000, "{expected:?} {converted:?}");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_message_on_no_person_the_table_cannot_price_is_counted_not_priced(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // A call of a model the table has no row for, naming an address that is
    // no member.
    let mut unpriced = export_with("s-new", &[("user.email", "new@kestrel.example")]);
    if let Some(slot) =
        unpriced.pointer_mut("/resourceLogs/0/scopeLogs/0/logRecords/0/attributes/2")
    {
        *slot = json!({ "key": "model", "value": { "stringValue": "gemini-made-up-9" } });
    }
    let sent = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&unpriced).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(sent.status, StatusCode::OK);
    let (status, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{people}");
    // Counted as not priced, so People shows "not priced yet", not 0.00.
    assert_eq!(people["no_person_messages"], 1, "{people}");
    assert_eq!(people["no_person_not_priced"], 1, "{people}");
    assert_eq!(people["no_person"][0]["messages"], 1);
    assert_eq!(people["no_person"][0]["not_priced"], 1);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_import_preview_says_which_no_person_messages_move(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    for body in [
        export_with("s-nora", &[("user.email", "Nora@acme.example")]),
        export_with("s-gh", &[("user.name", "nora-gh")]),
        export_with("s-other", &[("user.email", "someone@else.example")]),
    ] {
        let sent = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            serde_json::to_vec(&body).unwrap(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(sent.status, StatusCode::OK);
    }
    let import = |preview: bool| {
        call(
            &kestrel.app,
            Method::POST,
            "/api/v1/members/import",
            &kestrel.session,
            Some(json!({
                "csv": "email,name,other_ids\nnora@acme.example,Nora Hale,nora-gh\nzed@acme.example,Zed,\n",
                "preview": preview,
                "send_invites": false
            })),
        )
    };
    let (status, preview) = import(true).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["moves"], 2);
    assert_eq!(preview["rows"][0]["moves"], 2);
    assert_eq!(preview["rows"][1]["moves"], 0);
    let (status, done) = import(false).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{done}");
    let people = people_by_session(&pool, kestrel.organization_id)
        .await
        .unwrap();
    assert!(people.contains(&("s-gh".to_owned(), "nora@acme.example".to_owned())));
    assert!(people.contains(&("s-nora".to_owned(), "nora@acme.example".to_owned())));
}

/// Onboarding round 8: a re-import promised that a claim through the
/// shared token would move onto Kira, who holds a token of her own. The
/// preview counts by the rule the move uses, and says what stays.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_import_preview_leaves_refused_claims_on_no_person(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "kira@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let kira = invited["member"]["id"].as_str().unwrap().to_owned();
    let (status, own) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Kira's laptop", "person_id": kira})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{own}");
    for body in [
        export_with("s-kira", &[("user.email", "kira@acme.example")]),
        export_with("s-zoe", &[("user.email", "zoe@acme.example")]),
    ] {
        let sent = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            serde_json::to_vec(&body).unwrap(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(sent.status, StatusCode::OK);
    }
    let import = |preview: bool| {
        call(
            &kestrel.app,
            Method::POST,
            "/api/v1/members/import",
            &kestrel.session,
            Some(json!({
                "csv": "email,name\nkira@acme.example,Kira Ivanova\nzoe@acme.example,Zoe Park\n",
                "preview": preview,
                "send_invites": false
            })),
        )
    };
    let (status, preview) = import(true).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["moves"], 1, "{preview}");
    assert_eq!(preview["stay_claimed"], 1, "{preview}");
    assert_eq!(preview["stay_before_cutoff"], 0, "{preview}");
    assert_eq!(preview["rows"][0]["moves"], 0);
    assert_eq!(preview["rows"][0]["stays"], 1);
    assert_eq!(preview["rows"][1]["moves"], 1);
    assert_eq!(preview["rows"][1]["stays"], 0);
    let (status, done) = import(false).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{done}");
    // What the preview said: Zoe's moved, Kira's claim stayed.
    let people = people_by_session(&pool, kestrel.organization_id)
        .await
        .unwrap();
    assert!(people.contains(&("s-zoe".to_owned(), "zoe@acme.example".to_owned())));
    assert!(people.contains(&("s-kira".to_owned(), "no person".to_owned())));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn no_person_telemetry_moves_to_the_member_an_id_is_added_to(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let post = |body: Value| {
        send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            serde_json::to_vec(&body).unwrap(),
            false,
        )
    };
    // Rollout week: an old address, and Copilot's GitHub login.
    for body in [
        export_with(
            "s-old",
            &[
                ("user.email", "ana@old.example"),
                ("host.name", "ana-laptop"),
            ],
        ),
        export_with("s-login", &[("user.name", "ana-gh")]),
    ] {
        assert_eq!(post(body).await.unwrap().status, StatusCode::OK);
    }
    let (status, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{people}");
    assert_eq!(people["no_person_messages"], 2);
    let ids: Vec<(&str, &str)> = people["no_person"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| {
            (
                id["attribute"].as_str().unwrap(),
                id["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        ids,
        [("user.name", "ana-gh"), ("user.email", "ana@old.example")]
    );
    assert_eq!(people["no_person"][1]["hosts"], json!(["ana-laptop"]));

    // "This is Ana": adding the ids moves the earlier messages to her.
    let ana: Uuid = sqlx::query_scalar("SELECT id FROM people WHERE organization_id = $1")
        .bind(kestrel.organization_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, member) = call(
        &kestrel.app,
        Method::PATCH,
        &format!("/api/v1/members/{ana}"),
        &kestrel.session,
        Some(json!({"other_ids": ["ana@old.example", "ana-gh"]})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{member}");
    assert_eq!(
        people_by_session(&pool, kestrel.organization_id)
            .await
            .unwrap(),
        [
            ("s-login".to_owned(), "ana.silva@acme.example".to_owned()),
            ("s-old".to_owned(), "ana.silva@acme.example".to_owned()),
        ]
    );
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(people["no_person_messages"], 0);
    // The ids named her without proof: they show as claims, with the host.
    let claims: Vec<(&str, &str)> = people["claimed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| {
            (
                id["attribute"].as_str().unwrap(),
                id["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        claims,
        [("user.email", "ana@old.example"), ("user.name", "ana-gh")]
    );

    // A new member's own address moves what waited for it, too.
    assert_eq!(
        post(export_with(
            "s-bruno",
            &[("user.email", "bruno@acme.example")]
        ))
        .await
        .unwrap()
        .status,
        StatusCode::OK
    );
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "bruno@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let people = people_by_session(&pool, kestrel.organization_id)
        .await
        .unwrap();
    assert!(
        people.contains(&("s-bruno".to_owned(), "bruno@acme.example".to_owned())),
        "{people:?}"
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_message_with_several_ids_counts_once_on_no_person(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let body = export_with(
        "s-both",
        &[("user.email", "ana@old.example"), ("user.id", "ana-7")],
    );
    let sent = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        serde_json::to_vec(&body).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(sent.status, StatusCode::OK);
    let (status, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{people}");
    assert_eq!(people["no_person_messages"], 1);
    let rows = people["no_person"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{people}");
    assert_eq!(rows[0]["id"], "ana@old.example");
    assert_eq!(rows[0]["messages"], 1);
    assert_eq!(rows[0]["also"], json!(["user.id=ana-7"]));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_token_for_one_person_puts_everything_on_them_whatever_the_agent_claims(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "bruno@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let bruno = invited["member"]["id"].as_str().unwrap().to_owned();
    let (status, token) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Bruno's laptop", "person_id": bruno})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{token}");
    assert_eq!(token["pins_person"], true);
    assert_eq!(token["person_id"], bruno.as_str());
    // A read token is never for someone else.
    let (status, _) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "read", "person_id": bruno})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Bruno's machine claims to be Ana: the token wins.
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        token["token"].as_str().unwrap(),
        "application/json",
        serde_json::to_vec(&export_with(
            "s-claim",
            &[("user.email", "ana.silva@acme.example")],
        ))
        .unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    let row: (String, String, bool) = sqlx::query_as(
        "SELECT e.payload->'message'->>'person', e.payload->'message'->'signals'->'resource'->>'person_by', r.person_pinned
         FROM events e JOIN received_records r ON r.id = e.payload->'message'->>'received'
         WHERE e.organization_id = $1 AND e.kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        ("bruno@acme.example".to_owned(), "token".to_owned(), true)
    );
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(people["claimed"], json!([]));
    // People shows the id that named someone else beside the token's
    // person, so a shared token or copied settings file stands out.
    let mismatches = people["token_mismatches"].as_array().unwrap();
    assert_eq!(mismatches.len(), 1, "{people}");
    let mismatch = &mismatches[0];
    assert_eq!(mismatch["person"], "bruno@acme.example");
    assert_eq!(mismatch["attribute"], "user.email");
    assert_eq!(mismatch["id"], "ana.silva@acme.example");
    assert_eq!(mismatch["names"], "ana.silva@acme.example");
    assert_eq!(mismatch["messages"], 1);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_shared_token_cannot_name_a_member_who_has_a_token_of_their_own(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "kira@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let kira = invited["member"]["id"].as_str().unwrap().to_owned();
    let (status, own) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Kira's laptop", "person_id": kira})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{own}");
    let shared = |session: &str, email: &str| {
        serde_json::to_vec(&export_with(session, &[("user.email", email)])).unwrap()
    };
    // Someone without their token file claims Kira through the shared
    // token; a new hire with no token of her own claims Ana.
    for (session, email) in [
        ("s-kira", "kira@acme.example"),
        ("s-ana", "ana.silva@acme.example"),
    ] {
        let answer = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            &kestrel.organization_token,
            "application/json",
            shared(session, email),
            false,
        )
        .await
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
    }
    let rows: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT e.payload->'message'->>'session_id', e.payload->'message'->>'person',
                e.payload->'message'->'signals'->'resource'->>'person_by',
                e.payload->'message'->'signals'->'resource'->>'claim_refused'
         FROM events e WHERE e.organization_id = $1 AND e.kind = 'message'
         ORDER BY 1",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "s-ana".to_owned(),
                "ana.silva@acme.example".to_owned(),
                Some("user.email".to_owned()),
                None
            ),
            (
                "s-kira".to_owned(),
                "no person".to_owned(),
                Some("claim_refused".to_owned()),
                Some("user.email".to_owned())
            ),
        ]
    );
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(people["no_person_messages"], 1, "{people}");
    assert_eq!(people["no_person_claims_refused"], 1, "{people}");
    assert_eq!(people["no_person"][0]["claim_through_gateway"], false);
    assert_eq!(people["no_person"][0]["id"], "kira@acme.example");
    assert_eq!(
        people["no_person"][0]["claims_token_holder"],
        "kira@acme.example"
    );
    // A change to the members moves nothing onto Kira either.
    let (status, _) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "li@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED);
    let on_kira: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events e WHERE e.organization_id = $1 AND e.kind = 'message'
         AND e.payload->'message'->>'person' = 'kira@acme.example'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(on_kira, 0);
    // Once her token is revoked, the claim names her again: the next change
    // to members moves the message, without the old refusal.
    let (status, _) = call(
        &kestrel.app,
        Method::DELETE,
        &format!("/api/v1/api-tokens/{}", own["id"].as_str().unwrap()),
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "mei@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED);
    let moved: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT e.payload->'message'->'signals'->'resource'->>'person_by',
                e.payload->'message'->'signals'->'resource'->>'claim_refused'
         FROM events e WHERE e.organization_id = $1 AND e.kind = 'message'
         AND e.payload->'message'->>'person' = 'kira@acme.example'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(moved, (Some("user.email".to_owned()), None));
}

/// Whom a session's newest message event is on.
async fn person_of_session(
    pool: &PgPool,
    organization: uuid::Uuid,
    session: &str,
) -> TestResult<String> {
    Ok(sqlx::query_scalar(
        "SELECT e.payload->'message'->>'person' FROM events e
         WHERE e.organization_id = $1 AND e.kind = 'message'
         AND e.payload->'message'->>'session_id' = $2
         ORDER BY e.recorded_at DESC LIMIT 1",
    )
    .bind(organization)
    .bind(session)
    .fetch_one(pool)
    .await?)
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn this_is_moves_an_ids_messages_to_a_member_with_a_token_of_their_own(pool: PgPool) {
    // Onboarding round 9 (platform admin, 200 people): Omar's own token
    // came after shared-token usage under a personal address nobody knew.
    // Saving that address on him moved nothing, while the toast said it
    // had, and the Overview and the import preview counted the message
    // differently. An org manager's "This is…" is an explicit choice that
    // the shared token cannot make: it moves the messages (ADR 0046).
    let kestrel = kestrel(&pool).await.unwrap();
    let shared = |session: &str, email: &str| {
        serde_json::to_vec(&export_with(session, &[("user.email", email)])).unwrap()
    };
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        shared("s-pat", "Pat.K@gmail.example"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK);
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "omar@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let omar = invited["member"]["id"].as_str().unwrap().to_owned();
    let (status, own) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Omar's laptop", "person_id": omar})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{own}");
    // Saving the address on Omar by hand moves nothing, as the shared
    // token cannot name him; People, the Overview and the import preview
    // all count it as naming a member with a token of their own.
    let (status, _) = call(
        &kestrel.app,
        Method::PATCH,
        &format!("/api/v1/members/{omar}"),
        &kestrel.session,
        Some(json!({"other_ids": ["pat.k@gmail.example"]})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        person_of_session(&pool, kestrel.organization_id, "s-pat")
            .await
            .unwrap(),
        "no person"
    );
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(people["no_person_messages"], 1, "{people}");
    assert_eq!(people["no_person_claims_refused"], 1, "{people}");
    assert_eq!(
        people["no_person"][0]["claims_token_holder"],
        "omar@acme.example"
    );
    let (status, preview) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members/import",
        &kestrel.session,
        Some(json!({"csv": "email\nomar@acme.example\n", "preview": true, "send_invites": false})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["stay_claimed"], 1, "{preview}");
    assert_eq!(preview["moves"], 0, "{preview}");
    // "This is Omar" moves it, case aside, and keeps the id on him.
    let (status, done) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/telemetry-people/this-is",
        &kestrel.session,
        Some(json!({"attribute": "user.email", "id": "pat.k@gmail.example", "person_id": omar})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(
        done,
        json!({"person": "omar@acme.example", "moved": 1, "before_cutoff": 0, "id_saved": true})
    );
    assert_eq!(
        person_of_session(&pool, kestrel.organization_id, "s-pat")
            .await
            .unwrap(),
        "omar@acme.example"
    );
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(people["no_person_messages"], 0, "{people}");
    assert_eq!(people["no_person_claims_refused"], 0, "{people}");
    // Later shared-token usage under the address still cannot name him:
    // only another explicit choice moves it.
    send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        shared("s-pat-2", "pat.k@gmail.example"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        person_of_session(&pool, kestrel.organization_id, "s-pat-2")
            .await
            .unwrap(),
        "no person"
    );
    // An attribute telemetry does not name people by is refused, and so is
    // a member who is not in the organization.
    let (status, done) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/telemetry-people/this-is",
        &kestrel.session,
        Some(json!({"attribute": "host.name", "id": "x", "person_id": omar})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::BAD_REQUEST, "{done}");
    let (status, done) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/telemetry-people/this-is",
        &kestrel.session,
        Some(json!({"attribute": "user.email", "id": "pat.k@gmail.example", "person_id": uuid::Uuid::nil()})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND, "{done}");
}

/// A message's session, person, `person_by`, `claim_refused` and
/// `sent_with`.
type SignalRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Resource attributes for [`export_with`].
type Attributes<'a> = [(&'a str, &'a str)];

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_gateway_token_names_a_member_with_a_token_of_their_own_by_the_gateways_ids(
    pool: PgPool,
) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "kira@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let kira = invited["member"]["id"].as_str().unwrap().to_owned();
    let (status, own) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Kira's Codex", "person_id": kira})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{own}");
    // A gateway token is for everyone, and only an organization token is one.
    for body in [
        json!({"kind": "organization", "person_id": kira, "gateway": true}),
        json!({"kind": "service", "gateway": true}),
    ] {
        let (status, _) = call(
            &kestrel.app,
            Method::POST,
            "/api/v1/api-tokens",
            &kestrel.session,
            Some(body),
        )
        .await
        .unwrap();
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, gateway) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Claude apps gateway", "gateway": true})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{gateway}");
    assert_eq!(gateway["gateway"], true);
    assert_eq!(gateway["pins_person"], false);
    let identity = [
        ("user.email", "kira@acme.example"),
        ("identity.source", "gateway-oidc"),
    ];
    // The same gateway-signed event for Kira, once relayed with the gateway
    // token and once with the shared token. The identity.source text is the
    // same on both: only the token decides. Then an enduser.id through the
    // gateway token, which no gateway sign-in stamps, and a shared-token
    // event that says itself it came with a gateway token.
    let gateway_token = gateway["token"].as_str().unwrap();
    let shared = kestrel.organization_token.as_str();
    let sends: [(&str, &str, &Attributes); 4] = [
        ("s-gw", gateway_token, &identity),
        ("s-shared", shared, &identity),
        (
            "s-gw-enduser",
            gateway_token,
            &[("enduser.id", "kira@acme.example")],
        ),
        (
            "s-forged",
            shared,
            &[
                ("user.email", "kira@acme.example"),
                ("sent_with", "gateway_token"),
            ],
        ),
    ];
    for (session, token, attributes) in sends {
        let answer = send(
            &kestrel.app,
            "/api/v1/ingest/otlp/v1/logs",
            token,
            "application/json",
            serde_json::to_vec(&export_with(session, attributes)).unwrap(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
    }
    let rows: Vec<SignalRow> = sqlx::query_as(
        "SELECT e.payload->'message'->>'session_id', e.payload->'message'->>'person',
                    e.payload->'message'->'signals'->'resource'->>'person_by',
                    e.payload->'message'->'signals'->'resource'->>'claim_refused',
                    e.payload->'message'->'signals'->'resource'->>'sent_with'
             FROM events e WHERE e.organization_id = $1 AND e.kind = 'message'
             ORDER BY 1",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let text = |value: &str| Some(value.to_owned());
    assert_eq!(
        rows,
        [
            (
                "s-forged".to_owned(),
                "no person".to_owned(),
                text("claim_refused"),
                text("user.email"),
                None
            ),
            (
                "s-gw".to_owned(),
                "kira@acme.example".to_owned(),
                text("user.email"),
                None,
                text("gateway_token")
            ),
            (
                "s-gw-enduser".to_owned(),
                "no person".to_owned(),
                text("claim_refused"),
                text("enduser.id"),
                text("gateway_token")
            ),
            (
                "s-shared".to_owned(),
                "no person".to_owned(),
                text("claim_refused"),
                text("user.email"),
                None
            ),
        ]
    );
    let through_gateway: bool = sqlx::query_scalar(
        "SELECT through_gateway FROM received_records r JOIN events e
           ON r.id = e.payload->'message'->>'received'
         WHERE e.organization_id = $1 AND e.payload->'message'->>'session_id' = 's-gw'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(through_gateway);
    let (_, people) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/telemetry-people",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        people["claimed"],
        json!([{
            "person": "kira@acme.example",
            "attribute": "user.email",
            "id": "kira@acme.example",
            "through_gateway": true,
            "messages": 1,
            "hosts": [],
        }]),
        "{people}"
    );
    assert_eq!(people["no_person_messages"], 3, "{people}");
    // All three named a member and were refused; only the enduser.id came
    // with the gateway token, relayed but not signed in by it.
    assert_eq!(people["no_person_claims_refused"], 3, "{people}");
    let through: Vec<&Value> = people["no_person"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["claim_through_gateway"] == true)
        .collect();
    assert_eq!(through.len(), 1, "{people}");
    assert_eq!(through[0]["attribute"], "enduser.id");
    let (_, tokens) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/api-tokens",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    let listed = tokens
        .as_array()
        .unwrap()
        .iter()
        .find(|token| token["id"] == gateway["id"])
        .unwrap();
    assert_eq!(listed["gateway"], true);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_gateway_message_on_no_person_moves_to_a_member_with_a_token_of_their_own(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, invited) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/members",
        &kestrel.session,
        Some(json!({"email": "kira@acme.example"})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{invited}");
    let kira = invited["member"]["id"].as_str().unwrap().to_owned();
    for body in [
        json!({"kind": "organization", "person_id": kira}),
        json!({"kind": "organization", "gateway": true}),
    ] {
        let (status, created) = call(
            &kestrel.app,
            Method::POST,
            "/api/v1/api-tokens",
            &kestrel.session,
            Some(body),
        )
        .await
        .unwrap();
        assert_eq!(status, StatusCode::CREATED, "{created}");
        if created["gateway"] == true {
            // Her identity provider's address is not her member email yet,
            // so both land on no person: through the gateway token and
            // through the shared token.
            for (session, token) in [
                ("s-gw", created["token"].as_str().unwrap()),
                ("s-shared", kestrel.organization_token.as_str()),
            ] {
                let answer = send(
                    &kestrel.app,
                    "/api/v1/ingest/otlp/v1/logs",
                    token,
                    "application/json",
                    serde_json::to_vec(&export_with(
                        session,
                        &[("user.email", "kira@idp.example")],
                    ))
                    .unwrap(),
                    false,
                )
                .await
                .unwrap();
                assert_eq!(answer.status, StatusCode::OK);
            }
        }
    }
    // A message stored before senders' own sent_with was dropped may carry
    // one: the received record, not the signal, says it came through a
    // gateway.
    sqlx::query(
        "UPDATE events SET payload = jsonb_set(payload, '{message,signals,resource,sent_with}', '\"gateway_token\"')
         WHERE organization_id = $1 AND kind = 'message' AND payload->'message'->>'session_id' = 's-shared'",
    )
    .bind(kestrel.organization_id)
    .execute(&pool)
    .await
    .unwrap();
    // Giving her the address moves the gateway's message to her; the shared
    // token's stays, as it cannot name someone with a token of their own.
    let (status, _) = call(
        &kestrel.app,
        Method::PATCH,
        &format!("/api/v1/members/{kira}"),
        &kestrel.session,
        Some(json!({"other_ids": ["kira@idp.example"]})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        people_by_session(&pool, kestrel.organization_id)
            .await
            .unwrap(),
        [
            ("s-gw".to_owned(), "kira@acme.example".to_owned()),
            ("s-shared".to_owned(), "no person".to_owned()),
        ]
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_revoked_token_still_sent_is_listed_as_refused(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let (status, created) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/api-tokens",
        &kestrel.session,
        Some(json!({"kind": "organization", "name": "Tomas's laptop", "person_id": null})),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let (_, refused) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/api-tokens/refused",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(refused, json!([]));
    let (status, _) = call(
        &kestrel.app,
        Method::DELETE,
        &format!("/api/v1/api-tokens/{id}"),
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::NO_CONTENT);
    // Revoked and not sent since: not listed.
    let (_, refused) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/api-tokens/refused",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(refused, json!([]));
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        created["token"].as_str().unwrap(),
        "application/json",
        serde_json::to_vec(&export_with("s-revoked", &[])).unwrap(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    let (status, refused) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/api-tokens/refused",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    let refused = refused.as_array().unwrap();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["id"], id.as_str());
    assert_eq!(refused[0]["name"], "Tomas's laptop");
    assert!(refused[0]["last_refused_at"].is_string());
}

/// Posts a token entries body with the `Content-Type` given, or none.
async fn post_entries(
    kestrel: &Kestrel,
    content_type: Option<&str>,
    body: &[u8],
) -> TestResult<Answer> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/token-entries")
        .header(header::AUTHORIZATION, format!("Bearer {}", kestrel.service));
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let response = kestrel
        .app
        .clone()
        .oneshot(request.body(Body::from(body.to_vec()))?)
        .await?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok(Answer {
        status,
        content_type,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    })
}

/// Kestrel with the price table the service ships, as it loads at start.
async fn priced(pool: &PgPool) -> TestResult<Kestrel> {
    let kestrel = kestrel(pool).await?;
    let rows =
        tokencontroller_server::price_table::built_in().map_err(|error| error.to_string())?;
    tokencontroller_server::price_table::store_managed(pool, &rows).await?;
    Ok(kestrel)
}

async fn post_json(kestrel: &Kestrel, body: &Value) -> TestResult<Answer> {
    post_entries(
        kestrel,
        Some("application/json"),
        &serde_json::to_vec(body)?,
    )
    .await
}

/// The messages that count: message events no later record of the same
/// call supersedes.
async fn message_count(pool: &PgPool, organization_id: Uuid) -> TestResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM events e WHERE e.organization_id = $1 AND e.kind = 'message'
         AND NOT EXISTS (SELECT 1 FROM events later WHERE later.supersedes = e.id)",
    )
    .bind(organization_id)
    .fetch_one(pool)
    .await?)
}

/// One Anthropic Messages call of the support bot, its `usage` pasted as
/// the API returned it.
fn anthropic_call() -> Value {
    json!({
        "agent_harness": "support-desk",
        "provider": "anthropic",
        "model": "claude-sonnet-5",
        "started_at": "2026-03-18T09:12:00Z",
        "ended_at": "2026-03-18T09:12:09Z",
        "response_id": "msg_01KestrelSupport1182",
        "usage_format": "anthropic",
        "usage": {
            "input_tokens": 1_000_000,
            "cache_creation_input_tokens": 300_000,
            "cache_read_input_tokens": 1_000_000,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 200_000,
                "ephemeral_1h_input_tokens": 100_000
            },
            "output_tokens": 100_000,
            "server_tool_use": { "web_search_requests": 3, "web_fetch_requests": 2 },
            "service_tier": "standard"
        },
        "tags": { "client": "acme" }
    })
}

/// One `OpenAI` call: 2,000,000 input tokens of which 1,600,000 were read
/// from the cache, and 200,000 output tokens of which 150,000 reasoned.
fn openai_usage(chat: bool) -> Value {
    if chat {
        json!({
            "prompt_tokens": 2_000_000,
            "prompt_tokens_details": { "cached_tokens": 1_600_000, "audio_tokens": 0 },
            "completion_tokens": 200_000,
            "completion_tokens_details": { "reasoning_tokens": 150_000 },
            "total_tokens": 2_200_000
        })
    } else {
        json!({
            "input_tokens": 2_000_000,
            "input_tokens_details": { "cached_tokens": 1_600_000 },
            "output_tokens": 200_000,
            "output_tokens_details": { "reasoning_tokens": 150_000 },
            "total_tokens": 2_200_000
        })
    }
}

fn openai_call(response_id: &str, chat: bool) -> Value {
    json!({
        "agent_harness": "support-desk",
        "provider": "openai",
        "model": "gpt-5",
        "started_at": "2026-03-18T10:00:00Z",
        "ended_at": "2026-03-18T10:00:12Z",
        "response_id": response_id,
        "usage_format": "openai",
        "usage": openai_usage(chat)
    })
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_anthropic_usage_object_is_priced_as_the_price_table_says(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let answer = post_json(&kestrel, &anthropic_call()).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // claude-sonnet-5 per million: input 2, 5-minute write 2.5 (the cache
    // write row), 1-hour write 4, cache read 0.2, output 10, a web search
    // 0.01. 2.00 + 0.50 + 0.40 + 0.20 + 1.00 + 0.03; web fetches are free.
    assert_eq!(answer.json["cost"], "4.13", "{}", answer.json);
    assert_eq!(answer.json["session_id"], "msg_01KestrelSupport1182");
    let tokens: Value = sqlx::query_scalar(
        "SELECT payload->'message'->'tokens' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tokens["cache_write_5m"], json!(200_000), "{tokens}");
    assert_eq!(tokens["cache_write_1h"], json!(100_000), "{tokens}");
    assert_eq!(tokens["web_search"], json!(3), "{tokens}");
    assert!(tokens.get("web_fetch").is_none(), "{tokens}");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_real_anthropic_usage_object_of_today_is_taken_as_it_came(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // A real Claude Haiku 5.5 call (`claude -p --output-format json`,
    // round-2 simulation), its usage pasted verbatim.
    let call = json!({
        "agent_harness": "nightly-summarizer",
        "provider": "anthropic",
        "model": "claude-haiku-5-5",
        "started_at": "2026-12-17T15:30:00Z",
        "ended_at": "2026-12-17T15:30:04Z",
        "response_id": "msg_01KestrelRealHaiku",
        "usage_format": "anthropic",
        "usage": {
            "input_tokens": 2,
            "cache_creation_input_tokens": 12324,
            "cache_read_input_tokens": 14494,
            "output_tokens": 5,
            "output_tokens_details": { "thinking_tokens": 0 },
            "server_tool_use": { "web_search_requests": 0, "web_fetch_requests": 0 },
            "service_tier": "standard",
            "cache_creation": { "ephemeral_1h_input_tokens": 12324, "ephemeral_5m_input_tokens": 0 },
            "inference_geo": "global",
            "iterations": [{
                "type": "message", "input_tokens": 2, "output_tokens": 5,
                "cache_read_input_tokens": 14494, "cache_creation_input_tokens": 12324,
                "cache_creation": { "ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 12324 }
            }],
            "speed": "standard"
        }
    });
    let answer = post_json(&kestrel, &call).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // claude-haiku-5-5 per million: input 0.1, 1-hour write 0.2, cache
    // read 0.01, output 0.5. 2 × 0.1 + 12,324 × 0.2 + 14,494 × 0.01 +
    // 5 × 0.5 = $0.00261244, Claude Code's own total_cost_usd.
    assert_eq!(answer.json["cost"], "0.00261244", "{}", answer.json);
    assert_eq!(answer.json["messages"], 1, "{}", answer.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn anthropic_compaction_and_advisor_steps_are_counted(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let mut call = anthropic_call();
    call["response_id"] = json!("msg_01KestrelAdvised");
    call["usage"] = json!({
        "input_tokens": 1_000_000,
        "output_tokens": 100_000,
        "iterations": [
            { "type": "compaction", "input_tokens": 1_000_000, "output_tokens": 0 },
            { "type": "message", "input_tokens": 400_000, "output_tokens": 40_000 },
            { "type": "advisor_message", "model": "claude-opus-5-5",
              "input_tokens": 1_000_000, "output_tokens": 100_000 },
            { "type": "message", "input_tokens": 600_000, "output_tokens": 60_000 }
        ]
    });
    let answer = post_json(&kestrel, &call).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // Sonnet 5 (input 2, output 10): 2,000,000 input with the compaction
    // and 100,000 output = 5.00. The Opus 5.5 advisor (input 4, output
    // 20): 4.00 + 2.00 = 6.00, as a message of its own model.
    assert_eq!(answer.json["cost"], "11.00", "{}", answer.json);
    assert_eq!(answer.json["messages"], 2, "{}", answer.json);
    let models: Vec<Value> = sqlx::query_scalar(
        "SELECT payload->'message'->'model' FROM events WHERE organization_id = $1 AND kind = 'message' ORDER BY id",
    )
    .bind(kestrel.organization_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let text = serde_json::to_string(&models).unwrap();
    assert!(text.contains("claude-opus-5-5"), "{text}");
    // Sent again, nothing more counts.
    let again = post_json(&kestrel, &call).await.unwrap();
    assert_eq!(again.json["cost"], "11.00", "{}", again.json);
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        2
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn anthropic_batch_and_us_only_calls_are_priced_at_their_own_rates(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // The standard call is 4.13: 4.10 of tokens and 0.03 of searches.
    let mut batch = anthropic_call();
    batch["response_id"] = json!("msg_01KestrelBatch");
    batch["usage"]["service_tier"] = json!("batch");
    let answer = post_json(&kestrel, &batch).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // Batch API: every token price halved; a search is a fee, not halved.
    assert_eq!(answer.json["cost"], "2.08", "{}", answer.json);

    let mut us = anthropic_call();
    us["response_id"] = json!("msg_01KestrelUs");
    us["usage"]["inference_geo"] = json!("us");
    let answer = post_json(&kestrel, &us).await.unwrap();
    // US-only inference: 1.1 × 4.10 + 0.03.
    assert_eq!(answer.json["cost"], "4.54", "{}", answer.json);

    let mut both = anthropic_call();
    both["response_id"] = json!("msg_01KestrelBatchUs");
    both["usage"]["service_tier"] = json!("batch");
    both["usage"]["inference_geo"] = json!("us");
    let answer = post_json(&kestrel, &both).await.unwrap();
    // 0.55 × 4.10 + 0.03, rounded to the cent.
    assert_eq!(answer.json["cost"], "2.285", "{}", answer.json);

    // Priority Tier is billed at standard prices.
    let mut priority = anthropic_call();
    priority["response_id"] = json!("msg_01KestrelPriority");
    priority["usage"]["service_tier"] = json!("priority");
    let answer = post_json(&kestrel, &priority).await.unwrap();
    assert_eq!(answer.json["cost"], "4.13", "{}", answer.json);

    // The messages list gives the same exact cost as the answer did, not
    // one rounded to the cent.
    let (status, messages) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/messages",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{messages}");
    let mut costs: Vec<&str> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["cost"].as_str().unwrap())
        .collect();
    costs.sort_unstable();
    assert_eq!(costs, ["2.08", "2.285", "4.13", "4.54"], "{messages}");

    // In a euro organization, sessions also show their cost in euros at
    // the rate of their month's last day, as Reports show that month.
    let (_, sessions) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/sessions",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(sessions["shown_currency"], "USD", "{sessions}");
    assert_eq!(
        sessions["sessions"][0]["shown_cost"],
        sessions["sessions"][0]["cost"]
    );
    sqlx::query("UPDATE organizations SET reporting_currency = 'EUR' WHERE id = $1")
        .bind(kestrel.organization_id)
        .execute(&pool)
        .await
        .unwrap();
    let (_, sessions) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/sessions",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    // No rate yet: dollars, and the list says so.
    assert_eq!(sessions["shown_currency"], "USD", "{sessions}");
    sqlx::query("INSERT INTO exchange_rates (day, currency, per_euro_nanos) VALUES ('2026-03-31', 'USD', 1250000000)")
        .execute(&pool)
        .await
        .unwrap();
    let (_, sessions) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/sessions",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(sessions["shown_currency"], "EUR", "{sessions}");
    let mut shown: Vec<(&str, &str)> = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| {
            (
                session["cost"].as_str().unwrap(),
                session["shown_cost"].as_str().unwrap(),
            )
        })
        .collect();
    shown.sort_unstable();
    // 2.285 / 1.25 = 1.828: the session's own cost converts, unrounded.
    assert_eq!(
        shown,
        [
            ("2.08", "1.66"),
            ("2.29", "1.83"),
            ("4.13", "3.30"),
            ("4.54", "3.63")
        ],
        "{sessions}"
    );
}

/// A gpt-6.2-sol call with 40,000 tokens written to the cache for 12 hours.
fn openai_cache_write_call(response_id: &str, tier: Option<&str>) -> Value {
    let signals = tier.map_or_else(|| json!({}), |tier| json!({ "service_tier": tier }));
    json!({
        "agent_harness": "support-desk",
        "provider": "openai",
        "model": "gpt-6.2-sol",
        "started_at": "2026-12-17T10:00:00Z",
        "ended_at": "2026-12-17T10:00:12Z",
        "response_id": response_id,
        "usage_format": "openai",
        "usage": {
            "input_tokens": 50_000,
            "input_tokens_details": {
                "cached_tokens": 0,
                "cache_write_tokens": 40_000,
                "cache_write_tokens_details": { "ttl_30m_tokens": 0, "ttl_12h_tokens": 40_000 }
            },
            "output_tokens": 800,
            "total_tokens": 50_800
        },
        "signals": signals
    })
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn openai_cache_writes_and_service_tiers_have_prices(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // 10,000 × 2 + 40,000 × 5 (12-hour write) + 800 × 10 = 0.228.
    let answer = post_json(&kestrel, &openai_cache_write_call("resp_kestrel12h", None))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["cost"], "0.228", "{}", answer.json);
    assert_eq!(answer.json["unpriced_kinds"], json!([]), "{}", answer.json);
    assert_eq!(answer.json["not_priced_yet"], 0, "{}", answer.json);

    // Fast mode, which OpenAI's answer still calls "priority": twice.
    let answer = post_json(
        &kestrel,
        &openai_cache_write_call("resp_kestrelfast", Some("priority")),
    )
    .await
    .unwrap();
    assert_eq!(answer.json["cost"], "0.456", "{}", answer.json);

    // The Batch API: half.
    let answer = post_json(
        &kestrel,
        &openai_cache_write_call("resp_kestrelbatch", Some("batch")),
    )
    .await
    .unwrap();
    assert_eq!(answer.json["cost"], "0.114", "{}", answer.json);

    // gpt-6.2-sol has no Flex processing: not priced yet, never zero and
    // never the standard price.
    let answer = post_json(
        &kestrel,
        &openai_cache_write_call("resp_kestrelflex", Some("flex")),
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["cost"], Value::Null, "{}", answer.json);
    assert_eq!(answer.json["not_priced_yet"], 1, "{}", answer.json);

    // A background call in the 8-hour completion window, as the request's
    // `background_options.completion_window` names it: 40 percent below
    // Standard. `service_tier: "8h"` reads the same.
    let mut windowed = openai_cache_write_call("resp_kestrel8h", Some("default"));
    windowed["signals"]["completion_window"] = json!("8h");
    let answer = post_json(&kestrel, &windowed).await.unwrap();
    assert_eq!(answer.json["cost"], "0.1368", "{}", answer.json);
    let answer = post_json(
        &kestrel,
        &openai_cache_write_call("resp_kestrel8htier", Some("8h")),
    )
    .await
    .unwrap();
    assert_eq!(answer.json["cost"], "0.1368", "{}", answer.json);
    let mut windowed = openai_cache_write_call("resp_kestrel2h", None);
    windowed["signals"]["completion_window"] = json!("2h");
    let answer = post_json(&kestrel, &windowed).await.unwrap();
    assert_eq!(answer.json["cost"], "0.1596", "{}", answer.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_litellm_usage_object_is_taken_as_it_came(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let usage = json!({
        "prompt_tokens": 2_100_000,
        "completion_tokens": 400_000,
        "total_tokens": 2_500_000,
        "prompt_tokens_details": {
            "cached_tokens": 1_800_000,
            "cache_creation_tokens": 200_000,
            "cache_creation_token_details": { "ephemeral_5m_input_tokens": 200_000 }
        },
        "completion_tokens_details": { "reasoning_tokens": 0 },
        "cache_creation_input_tokens": 200_000,
        "cache_read_input_tokens": 1_800_000
    });
    for (format, id) in [
        ("litellm", "chatcmpl-litellm1"),
        ("openai", "chatcmpl-litellm2"),
    ] {
        let mut call = anthropic_call();
        call["response_id"] = json!(id);
        call["usage_format"] = json!(format);
        call["usage"] = usage.clone();
        let answer = post_json(&kestrel, &call).await.unwrap();
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
        // Sonnet 5: 100,000 input × 2 + 1,800,000 cache read × 0.2 +
        // 200,000 5-minute writes × 2.5 + 400,000 output × 10.
        assert_eq!(answer.json["cost"], "5.06", "{format}: {}", answer.json);
    }
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_litellm_route_in_front_of_the_model_is_priced_at_its_provider(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // 1,000,000 input × 2 + 100,000 output × 10 at Sonnet 5's list price;
    // Bedrock's US cross-region profile is 10 percent more.
    for (index, (provider, model, cost)) in [
        (
            Some("aws_bedrock"),
            "bedrock/us.anthropic.claude-sonnet-5",
            "3.30",
        ),
        (
            Some("aws_bedrock"),
            "bedrock/anthropic.claude-sonnet-5",
            "3.00",
        ),
        (None, "bedrock/converse/anthropic.claude-sonnet-5", "3.00"),
        (Some("gcp_vertex"), "vertex_ai/claude-sonnet-5", "3.00"),
        (None, "vertex_ai/claude-sonnet-5", "3.00"),
        (None, "azure/claude-sonnet-5", "3.00"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut call = json!({
            "agent_harness": "litellm-proxy",
            "model": model,
            "started_at": "2026-12-17T10:00:00Z",
            "ended_at": "2026-12-17T10:00:05Z",
            "response_id": format!("chatcmpl-route{index}"),
            "usage_format": "litellm",
            "usage": { "prompt_tokens": 1_000_000, "completion_tokens": 100_000 }
        });
        if let Some(provider) = provider {
            call["provider"] = json!(provider);
        }
        let answer = post_json(&kestrel, &call).await.unwrap();
        assert_eq!(
            answer.status,
            StatusCode::CREATED,
            "{model}: {}",
            answer.json
        );
        assert_eq!(answer.json["cost"], cost, "{model}: {}", answer.json);
    }
    // An OpenRouter name in another usage object is a model of its own:
    // with no provider it is not read as Anthropic's.
    let call = json!({
        "agent_harness": "support-desk",
        "model": "anthropic/claude-sonnet-5",
        "started_at": "2026-12-17T10:00:00Z",
        "ended_at": "2026-12-17T10:00:05Z",
        "response_id": "gen-openrouter-route",
        "usage_format": "openai",
        "usage": { "prompt_tokens": 1_000_000, "completion_tokens": 100_000 }
    });
    let answer = post_json(&kestrel, &call).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["cost"], Value::Null, "{}", answer.json);
    let model: Value = sqlx::query_scalar(
        "SELECT payload->'message'->'model' FROM events WHERE organization_id = $1 AND kind = 'message' AND payload->'message'->>'session_id' = 'gen-openrouter-route'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(model, json!({ "model": "anthropic/claude-sonnet-5" }));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn openrouters_cost_is_kept_as_the_reported_cost(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let call = json!({
        "agent_harness": "support-desk",
        "provider": "openrouter",
        "model": "anthropic/claude-sonnet-5",
        "started_at": "2026-12-17T10:00:00Z",
        "ended_at": "2026-12-17T10:00:02Z",
        "response_id": "gen-kestrel-1",
        "usage_format": "openai",
        "usage": {
            "prompt_tokens": 194, "completion_tokens": 2, "total_tokens": 196,
            "prompt_tokens_details": { "cached_tokens": 0, "cache_write_tokens": 100 },
            "cost": 0.00095, "is_byok": false
        }
    });
    let answer = post_json(&kestrel, &call).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // OpenRouter has no rows in the price table: not priced yet.
    assert_eq!(answer.json["cost"], Value::Null, "{}", answer.json);
    let reported: Value = sqlx::query_scalar(
        "SELECT payload->'message'->'reported_cost' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(reported, Value::Null, "{reported}");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_openai_responses_usage_object_is_priced_as_the_price_table_says(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let answer = post_json(&kestrel, &openai_call("resp_0kestrel1", false))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // gpt-5 per million: input 1.25, cache read 0.125, output 10.
    // 400,000 uncached × 1.25 + 1,600,000 × 0.125 + 200,000 × 10.
    assert_eq!(answer.json["cost"], "2.70", "{}", answer.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_openai_chat_usage_object_is_priced_as_the_price_table_says(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let answer = post_json(&kestrel, &openai_call("chatcmpl-kestrel1", true))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["cost"], "2.70", "{}", answer.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn openai_cached_and_reasoning_tokens_are_not_counted_twice(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    let answer = post_json(&kestrel, &openai_call("resp_0kestrel2", false))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    let tokens: Value = sqlx::query_scalar(
        "SELECT payload->'message'->'tokens' FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // The cached tokens are taken out of input, and reasoning stays inside
    // output: together the kinds hold exactly the 2,200,000 OpenAI counted.
    assert_eq!(tokens["input"], json!(400_000), "{tokens}");
    assert_eq!(tokens["cache_read"], json!(1_600_000), "{tokens}");
    assert_eq!(tokens["output"], json!(200_000), "{tokens}");
    assert!(tokens.get("reasoning").is_none(), "{tokens}");
    let total: u64 = tokens
        .as_object()
        .unwrap()
        .values()
        .map(|count| count.as_u64().unwrap())
        .sum();
    assert_eq!(total, 2_200_000);
    // A field-for-field copy would have cost 4.70.
    assert_eq!(answer.json["cost"], "2.70");
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_response_sent_again_counts_once_with_or_without_a_session_id(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // A retry without a session id: the response id makes it the same
    // message, so the second record takes the place of the first.
    let first = post_json(&kestrel, &anthropic_call()).await.unwrap();
    let retry = post_json(&kestrel, &anthropic_call()).await.unwrap();
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.json);
    assert_eq!(retry.status, StatusCode::CREATED, "{}", retry.json);
    assert_eq!(retry.json["session_id"], first.json["session_id"]);
    assert_eq!(retry.json["cost"], "4.13");
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        1
    );

    // Two calls of one ticket, each sent on its own, are two messages of
    // one session; sending either again adds nothing.
    let mut one = openai_call("resp_0ticket1", false);
    one["session_id"] = json!("support-desk:1182");
    let mut two = openai_call("resp_0ticket2", true);
    two["session_id"] = json!("support-desk:1182");
    for body in [&one, &two, &one, &two] {
        let answer = post_json(&kestrel, body).await.unwrap();
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
        assert_eq!(answer.json["session_id"], "support-desk:1182");
    }
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        3
    );
    let last = post_json(&kestrel, &two).await.unwrap();
    assert_eq!(last.json["cost"], "5.40", "{}", last.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_body_without_the_json_content_type_is_refused_in_json(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let body = serde_json::to_vec(&anthropic_call()).unwrap();
    for content_type in [
        None,
        Some("application/x-www-form-urlencoded"),
        Some("text/plain"),
    ] {
        let answer = post_entries(&kestrel, content_type, &body).await.unwrap();
        assert_eq!(
            answer.status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{content_type:?}"
        );
        assert!(
            answer.content_type.starts_with("application/json"),
            "{}",
            answer.content_type
        );
        assert_eq!(answer.json["error"], "unsupported_media_type");
        assert!(
            answer.json["message"]
                .as_str()
                .unwrap()
                .contains("Content-Type: application/json"),
            "{}",
            answer.json
        );
    }
    let charset = post_entries(&kestrel, Some("application/json; charset=utf-8"), &body)
        .await
        .unwrap();
    assert_eq!(charset.status, StatusCode::CREATED, "{}", charset.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_body_that_is_not_json_is_refused_in_json(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let answer = post_entries(&kestrel, Some("application/json"), b"{\"model\": ")
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json["error"], "bad_request");
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .starts_with("the body is not valid JSON"),
        "{}",
        answer.json
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_usage_object_pasted_as_tokens_is_refused_with_the_way_to_send_it(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut body = anthropic_call();
    let usage = body["usage"].take();
    let object = body.as_object_mut().unwrap();
    object.remove("usage");
    object.remove("usage_format");
    object.insert("tokens".to_owned(), usage);
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let message = answer.json["message"].as_str().unwrap();
    assert!(
        message.contains("is a field of a provider's usage object"),
        "{message}"
    );
    assert!(message.contains("usage_format"), "{message}");
    assert!(!message.contains("enum"), "{message}");

    // Flattened, the provider's names are no token kinds either.
    body["tokens"] = json!({ "input_tokens": 2048, "cache_read_input_tokens": 18200 });
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .contains("is a field of a provider's usage object"),
        "{}",
        answer.json
    );
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        0
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_usage_object_without_its_format_is_refused_by_name(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut body = openai_call("resp_0kestrel3", false);
    body.as_object_mut().unwrap().remove("usage_format");
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .starts_with("usage_format is missing"),
        "{}",
        answer.json
    );

    // The wrong format names the field that does not fit.
    body["usage_format"] = json!("anthropic");
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.json["message"],
        "usage.input_tokens_details belongs to the openai usage object: set usage_format to \"openai\""
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_field_of_the_wrong_type_is_refused_by_name_in_plain_words(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut body = support_entry();
    body["tokens"]["output"] = json!("610");
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.json["message"],
        "tokens.output must be a whole number of tokens, 0 or more"
    );

    // In a list, the entry is named too; a missing field says so.
    let mut missing = support_entry();
    missing.as_object_mut().unwrap().remove("model");
    let answer = post_json(&kestrel, &json!([support_entry(), missing]))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.json["message"],
        "token entry 1 (counting from 0): model is missing"
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_docs_quick_start_runs_on_a_new_organization(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // The body of the call on Collect > Token entries endpoint, as written.
    let body = json!({
        "agent_harness": "support-desk",
        "agent_name": "email answers",
        "provider": "anthropic",
        "model": "claude-sonnet-5",
        "session_id": "support-desk:1182",
        "started_at": "2026-03-18T09:12:00Z",
        "ended_at": "2026-03-18T09:14:10Z",
        "tokens": { "input": 4120, "output": 610, "cache_read": 18200 },
        "summary": "Answered refund question for order 1182",
        "project": "support",
        "tags": { "client": "acme" },
        "signals": { "queue": "refunds" }
    });
    let answer = post_json(&kestrel, &body).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.json["session_id"], "support-desk:1182");
    // 4,120 × 2 + 610 × 10 + 18,200 × 0.2 per million.
    assert_eq!(answer.json["cost"], "0.01798");
    // A project without a feature, written as the docs write labels.
    assert_eq!(answer.json["label"], "project_overhead");
    assert_eq!(
        answer.json["unknown_tags"],
        json!(["client: acme", "project: support"])
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn what_tc_export_writes_is_imported(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    // The header `tc export --csv` writes, a message in one part and a
    // message split in two.
    let file = "agent_harness,model,started_at,ended_at,tokens.input,tokens.output,tokens.cache_read,tokens.cache_write,tokens.cache_write_5m,tokens.cache_write_1h,tokens.web_search,summary,feature,project,session_id,message_id,fraction,cost,currency,label,status,assigned_by,reported_cost\n\
                claude-code,claude-sonnet-5,2026-09-18T09:12:00Z,2026-09-18T09:12:00Z,100,20,0,0,0,0,0,Cart fix,KD-214,,s-1,m-1,1,0.01,USD,assigned,open,rule,\n\
                claude-code,claude-sonnet-5,2026-09-18T09:20:00Z,2026-09-18T09:20:00Z,90,10,5,0,0,0,0,Cart fix,KD-214,,s-1,m-2,0.6,0.01,USD,assigned,open,hand,\n\
                claude-code,claude-sonnet-5,2026-09-18T09:20:00Z,2026-09-18T09:20:00Z,90,10,5,0,0,0,0,Cart fix,KD-215,,s-1,m-2,0.4,0.01,USD,assigned,open,hand,\n";
    let preview = send(
        &kestrel.app,
        "/api/v1/token-entries/csv/preview",
        &kestrel.session,
        "text/csv",
        file.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.json);
    assert_eq!(preview.json["ready"], 2, "{}", preview.json);
    assert_eq!(preview.json["problems"], json!([]));
    let imported = send(
        &kestrel.app,
        "/api/v1/token-entries/csv",
        &kestrel.session,
        "text/csv",
        file.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(imported.status, StatusCode::CREATED, "{}", imported.json);
    let entries = imported.json["token_entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(
        entries.iter().all(|entry| entry["messages"] == 1),
        "{}",
        imported.json
    );
    // m-2's parts split m-2 alone: m-1, sent whole, stays one line on KD-214.
    let state = AppState::new(pool.clone(), config(), kestrel.forwarder.clone());
    let log = tokencontroller_server::events::Log::load(&state, kestrel.organization_id)
        .await
        .unwrap();
    let fold = log.fold(time::OffsetDateTime::now_utc()).unwrap();
    let parts = |message: &str| -> Vec<String> {
        fold.lines()
            .iter()
            .filter(|line| line.message_id.as_str() == message)
            .map(|line| {
                line.tags
                    .get(&tokencontroller_core::TagName::feature())
                    .map(ToString::to_string)
                    .unwrap_or_default()
            })
            .collect()
    };
    assert_eq!(parts("m-1"), vec!["KD-214".to_owned()]);
    assert_eq!(parts("m-2"), vec!["KD-214".to_owned(), "KD-215".to_owned()]);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_token_kind_nothing_prices_is_refused_and_named(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut typo = support_entry();
    typo["tokens"]["outptu"] = json!(500);
    let answer = post_json(&kestrel, &typo).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.json);
    assert_eq!(
        answer.json["message"],
        "tokens.outptu is not a token kind Token Controller prices: use input, output, cache_read, cache_write, cache_write_5m, cache_write_1h, cache_write_30m, cache_write_12h, web_search, or add a row for outptu to your price table first"
    );
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        0
    );
    // In a list, the entry is named; nothing of the list is saved.
    let answer = post_json(&kestrel, &json!([support_entry(), typo]))
        .await
        .unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.json);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .starts_with("token entry 1 (counting from 0): tokens.outptu is not"),
        "{}",
        answer.json
    );
    assert_eq!(
        message_count(&pool, kestrel.organization_id).await.unwrap(),
        0
    );
    // A kind inside a message is checked too.
    let mut inside = support_entry();
    inside["tokens"] = json!({"input": 10, "reasoning": 4});
    inside["session_id"] = json!("support-desk:reasoning");
    inside["messages"] = json!([{"message_id": "m1", "at": "2026-09-18T09:12:00Z",
                                 "tokens": {"input": 10, "reasoning": 4}}]);
    let answer = post_json(&kestrel, &inside).await.unwrap();
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.json);
    assert!(
        answer.json["message"]
            .as_str()
            .unwrap()
            .starts_with("tokens.reasoning is not"),
        "{}",
        answer.json
    );
    // Signals of any name stay accepted.
    let mut extra = support_entry();
    extra["signals"]["sent_by"] = json!("nightly");
    let answer = post_json(&kestrel, &extra).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    // A kind the organization's price table has a row for is taken.
    let (status, row) = call(
        &kestrel.app,
        Method::POST,
        "/api/v1/price-table/rows",
        &kestrel.session,
        Some(
            json!({"provider": "anthropic", "model": "claude-sonnet-5", "kind": "reasoning",
                    "price_per_million": "1", "valid_from": "2026-01-01"}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let answer = post_json(&kestrel, &inside).await.unwrap();
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn answers_and_report_rows_add_up_to_the_exact_total(pool: PgPool) {
    let kestrel = priced(&pool).await.unwrap();
    // Five calls of 0.102 each (1,000 × 2 + 10,000 × 10 per million), one
    // per client: each answer says 0.102, not 0.10.
    for client in ["c1", "c2", "c3", "c4", "c5"] {
        let body = json!({
            "agent_harness": "support-desk",
            "provider": "anthropic",
            "model": "claude-sonnet-5",
            "session_id": format!("support-desk:{client}"),
            "started_at": "2026-03-18T09:12:00Z",
            "ended_at": "2026-03-18T09:12:09Z",
            "tokens": { "input": 1000, "output": 10000 },
            "tags": { "client": client }
        });
        let answer = post_json(&kestrel, &body).await.unwrap();
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
        assert_eq!(answer.json["cost"], "0.102", "{}", answer.json);
    }
    let (status, report) = call(
        &kestrel.app,
        Method::GET,
        "/api/v1/reports/cost?from=2026-03-01&to=2026-03-31&by=client",
        &kestrel.session,
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{report}");
    // Rounded to the cent on its own, each row reads 0.10 and the total
    // 0.51; the exact figures add up.
    assert_eq!(report["total"], "0.51");
    assert_eq!(report["total_exact"], "0.51");
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    for row in rows {
        assert_eq!(row["amount"], "0.10", "{row}");
        assert_eq!(row["amount_exact"], "0.102", "{row}");
    }
}

/// A burst of telemetry like the one before the outage of 2026-12-17:
/// a Claude Code fleet sends about 1,500 OTLP requests in five minutes to
/// an organization with a long history. Every request is answered, none
/// reads the organization's whole log, and each call is counted once.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_burst_of_telemetry_never_reads_the_whole_log(pool: PgPool) {
    const HISTORY: i64 = 20_000;
    const BURST: usize = 300;
    let kestrel = kestrel(&pool).await.unwrap();
    let answer = send(
        &kestrel.app,
        "/api/v1/ingest/otlp/v1/logs",
        &kestrel.organization_token,
        "application/json",
        CLAUDE_CODE_LOGS.as_bytes().to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json);
    // A long history: copies of that call in sessions of their own.
    sqlx::query(
        "INSERT INTO events (organization_id, id, recorded_at, kind, payload)
         SELECT e.organization_id, 'msg_history_' || g, e.recorded_at - g * interval '1 second', 'message',
                jsonb_set(e.payload, '{message,session_id}', to_jsonb('history-' || g))
         FROM events e, generate_series(1, $2) g
         WHERE e.organization_id = $1 AND e.kind = 'message'
         ORDER BY e.id LIMIT $2",
    )
    .bind(kestrel.organization_id)
    .bind(HISTORY)
    .execute(&pool)
    .await
    .unwrap();
    let whole_reads = kestrel.state.logs.whole_reads();

    let started = std::time::Instant::now();
    let mut burst = tokio::task::JoinSet::new();
    for _ in 0..BURST {
        let app = kestrel.app.clone();
        let token = kestrel.organization_token.clone();
        let body = CLAUDE_CODE_LOGS.replace(
            "6d1f7a2e-3b4c-4d5e-8f90-1a2b3c4d5e6f",
            &Uuid::new_v4().to_string(),
        );
        burst.spawn(async move {
            send(
                &app,
                "/api/v1/ingest/otlp/v1/logs",
                &token,
                "application/json",
                body.into_bytes(),
                true,
            )
            .await
            .map(|answer| (answer.status, answer.json))
            .map_err(|error| error.to_string())
        });
    }
    while let Some(joined) = burst.join_next().await {
        let (status, json) = joined.unwrap().unwrap();
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["partialSuccess"]["rejectedLogRecords"], json!(0));
    }
    let took = started.elapsed();
    let mut stderr = std::io::stderr().lock();
    writeln!(
        stderr,
        "{BURST} OTLP requests over a log of {HISTORY} messages took {took:?}"
    )
    .unwrap();

    assert_eq!(
        kestrel.state.logs.whole_reads(),
        whole_reads,
        "telemetry read only the rows added since"
    );
    let messages: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE organization_id = $1 AND kind = 'message'",
    )
    .bind(kestrel.organization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let burst = i64::try_from(BURST).unwrap();
    let expected = HISTORY.checked_add(2).unwrap();
    assert_eq!(
        messages,
        burst
            .checked_mul(2)
            .and_then(|calls| calls.checked_add(expected))
            .unwrap(),
        "two calls per request, once each"
    );
}
