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
    forwarder: Arc<Forwarder>,
    organization_id: Uuid,
    session: String,
    service: String,
    organization_token: String,
}

async fn kestrel(pool: &PgPool) -> TestResult<Kestrel> {
    let forwarder = Arc::new(Forwarder::default());
    let app = router(AppState::new(pool.clone(), config(), forwarder.clone()));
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
    assert!(answer.json["cost"].is_string(), "{}", answer.json);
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
            .contains("1 records carried content text")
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
async fn token_entries_take_any_token_kind_and_signal_and_keep_what_arrived(pool: PgPool) {
    let kestrel = kestrel(&pool).await.unwrap();
    let mut entry = support_entry();
    entry["tokens"]["reasoning"] = json!(250);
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
    assert_eq!(payload["tokens"]["reasoning"], json!(250));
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
