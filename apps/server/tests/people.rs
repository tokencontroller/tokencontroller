//! People against a real Postgres database: importing members from a CSV
//! file, and the member limit an import meets (docs: Account > People).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokencontroller_core::NoExtension;
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router};
use tower::ServiceExt as _;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| Uuid::new_v4().simple().to_string())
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

fn app(pool: &PgPool) -> Router {
    router(AppState::new(pool.clone(), config(), Arc::new(NoExtension)))
}

struct Answer {
    status: StatusCode,
    json: Value,
    text: String,
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    session: &str,
    body: Option<Value>,
) -> TestResult<Answer> {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("tc_session={session}"));
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body)?))?,
        None => request.body(Body::empty())?,
    };
    let response = app.clone().oneshot(request).await?;
    let status = response.status();
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok(Answer {
        status,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// A new organization with a signed-in org manager; returns the session.
async fn organization(pool: &PgPool, name: &str, email: &str) -> TestResult<String> {
    let mut conn = pool.acquire().await?;
    let created = tokencontroller_server::organizations::create(&mut conn, name, email)
        .await
        .map_err(|error| error.to_string())?;
    let session = secret::generate(secret::SESSION, key())?;
    sqlx::query("INSERT INTO sessions (token_hash, person_id, client, expires_at) VALUES ($1, $2, 'browser', now() + interval '1 day')")
        .bind(&session.hash)
        .bind(created.person_id)
        .execute(pool)
        .await?;
    Ok(session.token)
}

fn member<'a>(members: &'a Value, email: &str) -> Option<&'a Value> {
    members
        .as_array()?
        .iter()
        .find(|member| member["email"] == email)
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_org_manager_imports_people_with_their_teams_and_other_ids(pool: PgPool) {
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let file = "email,name,team,other_ids\n\
                arjun@fernhill.example,Arjun Rao,web,arjun-gh\n\
                Mei@Fernhill.example,Mei Lin,data,mei-gh;mei.lin@fernhill-old.example\n\
                priya@fernhill.example,Priya Shah,platform,\n";

    // The preview writes nothing and says what would happen.
    let preview = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.json["invited"], 2);
    assert_eq!(preview.json["updated"], 1);
    assert_eq!(preview.json["errors"], 0);
    assert_eq!(preview.json["imported"], false);
    assert_eq!(
        preview.json["new_values"],
        json!(["team: data", "team: platform", "team: web"])
    );
    assert_eq!(preview.json["rows"][1]["email"], "mei@fernhill.example");
    assert_eq!(preview.json["rows"][1]["outcome"], "invite");
    assert_eq!(preview.json["rows"][2]["outcome"], "update");
    let before = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    assert_eq!(before.json.as_array().unwrap().len(), 1);

    let imported = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "send_invites": false})),
    )
    .await
    .unwrap();
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.text);
    assert_eq!(imported.json["imported"], true);
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    let mei = member(&members.json, "mei@fernhill.example").unwrap();
    assert_eq!(mei["name"], "Mei Lin");
    assert_eq!(mei["status"], "invited");
    assert_eq!(mei["role"], "agent_manager");
    assert_eq!(mei["attributes"], json!({"team": "data"}));
    assert_eq!(
        mei["other_ids"],
        json!(["mei-gh", "mei.lin@fernhill-old.example"])
    );
    let own = member(&members.json, "priya@fernhill.example").unwrap();
    assert_eq!(own["name"], "Priya Shah");
    assert_eq!(own["role"], "org_manager");
    assert_eq!(own["attributes"], json!({"team": "platform"}));

    // The same file again changes nothing; a new team for Arjun moves him.
    let again = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(again.json["invited"], 0);
    assert_eq!(again.json["updated"], 0);
    let moved = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": "email,team\narjun@fernhill.example,data\n"})),
    )
    .await
    .unwrap();
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    let arjun = member(&members.json, "arjun@fernhill.example").unwrap();
    assert_eq!(arjun["attributes"], json!({"team": "data"}));
    assert_eq!(arjun["other_ids"], json!(["arjun-gh"]));
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_import_with_an_error_writes_nothing(pool: PgPool) {
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    // Mei's other id is Priya's own address.
    let file = "email,team,other_ids\n\
                arjun@fernhill.example,web,\n\
                mei@fernhill.example,data,priya@fernhill.example\n";
    let preview = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.json["errors"], 1);
    assert_eq!(preview.json["rows"][1]["outcome"], "error");
    assert_eq!(preview.json["rows"][1]["line"], 3);

    let refused = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file})),
    )
    .await
    .unwrap();
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.json["message"]
            .as_str()
            .unwrap()
            .starts_with("Line 3:"),
        "{}",
        refused.text
    );
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    assert_eq!(members.json.as_array().unwrap().len(), 1);

    // A column that is no attribute name is refused before any row.
    let unknown = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": "email,squad\narjun@fernhill.example,web\n", "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert!(unknown.text.contains("squad"), "{}", unknown.text);
}

struct ThreeMembers;

impl tokencontroller_server::hooks::ServiceHooks for ThreeMembers {
    fn member_limit<'a>(
        &'a self,
        _state: &'a AppState,
        _organization_id: Uuid,
    ) -> tokencontroller_server::hooks::HookFuture<
        'a,
        Option<tokencontroller_server::hooks::MemberLimit>,
    > {
        Box::pin(async {
            Ok(Some(tokencontroller_server::hooks::MemberLimit {
                max: 3,
                message: "This plan stops at three members.".to_owned(),
            }))
        })
    }
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_import_past_the_member_limit_is_refused(pool: PgPool) {
    let app = router(
        AppState::new(pool.clone(), config(), Arc::new(NoExtension))
            .with_hooks(Arc::new(ThreeMembers)),
    );
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let two = "email\narjun@fernhill.example\nmei@fernhill.example\n";
    let three = "email\narjun@fernhill.example\nmei@fernhill.example\nlea@fernhill.example\n";
    let refused = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": three, "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert!(refused.text.contains("three members"), "{}", refused.text);
    let fits = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": two, "send_invites": false})),
    )
    .await
    .unwrap();
    assert_eq!(fits.status, StatusCode::OK, "{}", fits.text);
}
