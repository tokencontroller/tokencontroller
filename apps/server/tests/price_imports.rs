//! Claude Code's managed prices over HTTP and the price import job, against
//! a real Postgres database and recorded Managed Settings API answers
//! (ADR 0031).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::macros::datetime;
use tokencontroller_core::NoExtension;
use tokencontroller_server::integrations::claude_code_prices::BETA;
use tokencontroller_server::integrations::price_connections;
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router};
use tower::ServiceExt as _;
use uuid::Uuid;
use wiremock::matchers::{header as has_header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

/// The secret key of this test run: made once, never written down.
fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}
const ADMIN_KEY: &str = "sk-ant-api01-kestrel-test";
const CONFIGURATION: &str = include_str!("fixtures/prices/managed_settings_configuration.json");
const GROUP: &str = include_str!("fixtures/prices/managed_settings_rbac_group.json");
const DEFAULT: &str = include_str!("fixtures/prices/managed_settings_rbac_group_default.json");
const NOT_FOUND: &str = include_str!("fixtures/prices/managed_settings_error_not_found.json");

const NOW: time::OffsetDateTime = datetime!(2026-12-09 06:00 UTC);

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
    state: AppState,
    app: Router,
    org_manager: String,
    agent_manager: String,
    mia: Uuid,
}

async fn session(pool: &PgPool, person_id: Uuid) -> TestResult<String> {
    let session = secret::generate(secret::SESSION, key())?;
    sqlx::query("INSERT INTO sessions (token_hash, person_id, client, expires_at) VALUES ($1, $2, 'browser', now() + interval '1 day')")
        .bind(&session.hash)
        .bind(person_id)
        .execute(pool)
        .await?;
    Ok(session.token)
}

async fn kestrel(pool: &PgPool) -> TestResult<Kestrel> {
    let state = AppState::new(pool.clone(), config(), Arc::new(NoExtension));
    let app = router(state.clone());
    let mut conn = pool.acquire().await?;
    let created = tokencontroller_server::organizations::create(
        &mut conn,
        "Kestrel Digital",
        "ana.silva@acme.example",
    )
    .await
    .map_err(|error| error.to_string())?;
    let mia: Uuid = sqlx::query_scalar(
        "INSERT INTO people (organization_id, email, name, joined_at) VALUES ($1, 'mia.krystof@acme.example', 'Mia Krystof', now()) RETURNING id",
    )
    .bind(created.organization_id)
    .fetch_one(pool)
    .await?;
    Ok(Kestrel {
        org_manager: session(pool, created.person_id).await?,
        agent_manager: session(pool, mia).await?,
        state,
        app,
        mia,
    })
}

struct Answer {
    status: StatusCode,
    json: Value,
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    session: &str,
    body: Option<(&str, String)>,
) -> TestResult<Answer> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("tc_session={session}"));
    let body = match body {
        Some((content_type, body)) => {
            request = request.header(header::CONTENT_TYPE, content_type);
            Body::from(body)
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(request.body(body)?).await?;
    let status = response.status();
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok(Answer {
        status,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    })
}

fn json_body(value: &Value) -> (&'static str, String) {
    ("application/json", value.to_string())
}

async fn post(k: &Kestrel, at: &str, body: Value) -> TestResult<Answer> {
    send(
        &k.app,
        Method::POST,
        at,
        &k.org_manager,
        Some(json_body(&body)),
    )
    .await
}

async fn anthropic() -> MockServer {
    let server = MockServer::start().await;
    for (at, status, body) in [
        ("/configuration", 200, CONFIGURATION),
        (
            "/rbac_groups/rbac_group_012rppKaSVsmTo6NqRDXQXNF",
            200,
            GROUP,
        ),
        ("/rbac_groups/rbac_group_01Gone", 404, NOT_FOUND),
        ("/rbac_group_default", 200, DEFAULT),
    ] {
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/organizations/claude_code/managed_settings{at}"
            )))
            .and(has_header("x-api-key", ADMIN_KEY))
            .and(has_header("anthropic-beta", BETA))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
    }
    server
}

/// The imported rows in force for a model and kind, by attribute.
async fn imported(k: &Kestrel, model: &str, kind: &str) -> TestResult<Vec<(Value, String)>> {
    let table = send(
        &k.app,
        Method::GET,
        &format!("/api/v1/price-table?model={model}"),
        &k.org_manager,
        None,
    )
    .await?;
    Ok(table
        .json
        .get("rows")
        .and_then(Value::as_array)
        .ok_or("no rows")?
        .iter()
        .filter(|row| row["source"] == "imported" && row["kind"] == kind)
        .map(|row| {
            (
                row["attribute"].clone(),
                row["price_per_million"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect())
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn managed_prices_import_per_group_and_leave_hand_rows_alone(pool: PgPool) -> TestResult<()> {
    let k = kestrel(&pool).await?;
    tokencontroller_server::price_table::load(&k.state).await?;
    let made = post(
        &k,
        "/api/v1/tags/contract/values",
        json!({"key": "claude-enterprise", "contract": {"provider": "anthropic", "kind": "metered"}}),
    )
    .await?;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.json);
    assert_eq!(
        post(
            &k,
            "/api/v1/attributes/team/values",
            json!({"key": "platform"})
        )
        .await?
        .status,
        StatusCode::CREATED
    );
    let mia = k.mia;
    let set = post(
        &k,
        &format!("/api/v1/people/{mia}/attributes"),
        json!({"name": "team", "key": "platform"}),
    )
    .await?;
    assert_eq!(set.status, StatusCode::CREATED, "{}", set.json);
    let yours = post(
        &k,
        "/api/v1/price-table/rows",
        json!({"provider": "anthropic", "model": "claude-sonnet-4-6", "kind": "output",
               "price_per_million": "11", "valid_from": "2026-01-01", "contract": "claude-enterprise"}),
    )
    .await?;
    assert_eq!(yours.status, StatusCode::CREATED, "{}", yours.json);

    let connect =
        json!({"key": ADMIN_KEY, "contract": "claude-enterprise", "attribute_name": "team"});
    let refused = send(
        &k.app,
        Method::POST,
        "/api/v1/price-connections",
        &k.agent_manager,
        Some(json_body(&connect)),
    )
    .await?;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let wrong = post(
        &k,
        "/api/v1/price-connections",
        json!({"key": ADMIN_KEY, "contract": "claude-enterprise", "attribute_name": "colour"}),
    )
    .await?;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    let added = post(&k, "/api/v1/price-connections", connect.clone()).await?;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.json);
    assert_eq!(added.json["key_hint"], "…test");
    assert!(!added.json.to_string().contains(ADMIN_KEY));
    let stored: String = sqlx::query_scalar("SELECT sealed_key FROM price_connections")
        .fetch_one(&pool)
        .await?;
    assert!(!stored.contains(ADMIN_KEY));
    assert_eq!(
        post(&k, "/api/v1/price-connections", connect).await?.status,
        StatusCode::CONFLICT
    );
    let id = added.json["id"].as_str().ok_or("no id")?.to_owned();

    // First import: only everyone else counts, the group has no value yet.
    let server = anthropic().await;
    let said = price_connections::import_due(k.state.clone(), &server.uri(), NOW).await?;
    let error: Option<String> = sqlx::query_scalar("SELECT last_error FROM price_connections")
        .fetch_one(&pool)
        .await?;
    assert!(said.starts_with("1 of 1"), "{said}: {error:?}");
    let input = imported(&k, "claude-sonnet-4-6", "input").await?;
    assert_eq!(input, vec![(Value::Null, "2.55".to_owned())]);
    // The hand row for the contract is a clash, not overwritten.
    assert!(
        imported(&k, "claude-sonnet-4-6", "output")
            .await?
            .is_empty()
    );
    let listed = send(
        &k.app,
        Method::GET,
        "/api/v1/price-connections",
        &k.org_manager,
        None,
    )
    .await?;
    let connection = &listed.json[0];
    assert_eq!(connection["mode"], "rbac_groups");
    assert_eq!(connection["status"], "ok");
    let groups: Vec<&str> = connection["groups"]
        .as_array()
        .ok_or("no groups")?
        .iter()
        .filter_map(|g| g["group_id"].as_str())
        .collect();
    assert_eq!(
        groups,
        vec!["rbac_group_012rppKaSVsmTo6NqRDXQXNF", "default"]
    );
    assert_eq!(connection["groups"][0]["overrides"][0]["input"], "2.4");
    assert_eq!(connection["groups"][1]["multiplier"], "0.85");
    assert_eq!(connection["clashes"][0]["model"], "claude-sonnet-4-6");
    assert_eq!(connection["clashes"][0]["kind"], "output");
    assert_eq!(connection["clashes"][0]["yours"], "11");

    // Map the group to team platform; the next import adds its rows.
    let mapped = send(
        &k.app,
        Method::PUT,
        &format!("/api/v1/price-connections/{id}/groups/rbac_group_012rppKaSVsmTo6NqRDXQXNF"),
        &k.org_manager,
        Some(json_body(&json!({"attribute_key": "platform"}))),
    )
    .await?;
    assert_eq!(mapped.status, StatusCode::OK, "{}", mapped.json);
    assert_eq!(mapped.json["groups"][0]["people"], 1);
    // One value stands for one group.
    sqlx::query(
        "INSERT INTO price_connection_groups (organization_id, connection_id, group_id, position, status)
         SELECT organization_id, connection_id, 'rbac_group_01Second', 5, 'active'
         FROM price_connection_groups WHERE connection_id = $1 LIMIT 1",
    )
    .bind(id.parse::<Uuid>()?)
    .execute(&k.state.db)
    .await?;
    let twice = send(
        &k.app,
        Method::PUT,
        &format!("/api/v1/price-connections/{id}/groups/rbac_group_01Second"),
        &k.org_manager,
        Some(json_body(&json!({"attribute_key": "platform"}))),
    )
    .await?;
    assert_eq!(twice.status, StatusCode::CONFLICT, "{}", twice.json);
    sqlx::query("DELETE FROM price_connection_groups WHERE group_id = 'rbac_group_01Second'")
        .execute(&k.state.db)
        .await?;
    price_connections::import_due(k.state.clone(), &server.uri(), NOW).await?;
    let input = imported(&k, "claude-sonnet-4-6", "input").await?;
    assert!(
        input.contains(&(json!("team: platform"), "2.4".to_owned())),
        "{input:?}"
    );
    assert!(
        input.contains(&(Value::Null, "2.55".to_owned())),
        "{input:?}"
    );

    // Reading again writes nothing new.
    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM events WHERE kind = 'price table row'")
            .fetch_one(&pool)
            .await?;
    sqlx::query("UPDATE price_connections SET import_requested_at = now()")
        .execute(&pool)
        .await?;
    price_connections::import_due(k.state.clone(), &server.uri(), NOW).await?;
    let after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM events WHERE kind = 'price table row'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(before, after);
    Ok(())
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_refused_key_shows_on_the_connection(pool: PgPool) -> TestResult<()> {
    let k = kestrel(&pool).await?;
    post(
        &k,
        "/api/v1/tags/contract/values",
        json!({"key": "claude-enterprise", "contract": {"provider": "anthropic", "kind": "metered"}}),
    )
    .await?;
    let added = post(&k, "/api/v1/price-connections", json!({"key": "sk-ant-api01-wrong", "contract": "claude-enterprise", "attribute_name": "team"})).await?;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.json);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}})))
        .mount(&server)
        .await;
    price_connections::import_due(k.state.clone(), &server.uri(), NOW).await?;
    let listed = send(
        &k.app,
        Method::GET,
        "/api/v1/price-connections",
        &k.org_manager,
        None,
    )
    .await?;
    assert_eq!(listed.json[0]["status"], "failing");
    assert!(
        listed.json[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("read:claude_code_managed_settings")
    );
    Ok(())
}
