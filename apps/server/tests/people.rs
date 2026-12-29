//! People against a real Postgres database: importing members from a CSV
//! file, and the member limit an import meets (docs: Account > People).

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokencontroller_core::NoExtension;
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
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

/// The app with a mail server at `smtp`.
fn app_with_mail(pool: &PgPool, smtp: String) -> Router {
    let config = Config {
        smtp_url: Some(smtp),
        smtp_from: Some("Token Controller <mail@fernhill.example>".to_owned()),
        ..config()
    };
    router(AppState::new(pool.clone(), config, Arc::new(NoExtension)))
}

/// A mail server that accepts everything and keeps each message's data.
async fn fake_smtp() -> TestResult<(String, Arc<Mutex<Vec<String>>>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("smtp://{}", listener.local_addr()?);
    let received = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&received);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let keep = Arc::clone(&keep);
            tokio::spawn(async move {
                let _served = serve_smtp(socket, keep).await;
            });
        }
    });
    Ok((url, received))
}

async fn serve_smtp(
    socket: tokio::net::TcpStream,
    keep: Arc<Mutex<Vec<String>>>,
) -> TestResult<()> {
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).lines();
    write.write_all(b"220 fake ESMTP\r\n").await?;
    let mut data: Option<String> = None;
    while let Some(line) = lines.next_line().await? {
        if let Some(body) = data.as_mut() {
            if let Some(soft) = line.strip_suffix('=') {
                body.push_str(soft);
                continue;
            }
            if line == "." {
                keep.lock()
                    .map_err(|_| "poisoned")?
                    .push(data.take().unwrap_or_default());
                write.write_all(b"250 queued\r\n").await?;
            } else {
                body.push_str(&line);
                body.push('\n');
            }
            continue;
        }
        let command = line.to_uppercase();
        if command.starts_with("EHLO") || command.starts_with("HELO") {
            write.write_all(b"250 fake\r\n").await?;
        } else if command.starts_with("DATA") {
            data = Some(String::new());
            write.write_all(b"354 go\r\n").await?;
        } else if command.starts_with("QUIT") {
            write.write_all(b"221 bye\r\n").await?;
            break;
        } else {
            write.write_all(b"250 ok\r\n").await?;
        }
    }
    Ok(())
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

/// Onboarding round 8: Google Workspace's user download was refused for
/// having no `email` column. It is read by its own column names; columns
/// that are no attribute name are left out and suspended accounts too.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_google_workspace_user_download_imports(pool: PgPool) {
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let file = "First Name [Required],Last Name [Required],Email Address [Required],Password [Required],Org Unit Path [Required],Team,Status [READ ONLY]\n\
                Mei,Lin,mei@fernhill.example,****,/Engineering,data,Active\n\
                Old,Hand,old@fernhill.example,****,/,web,Suspended\n";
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
    assert_eq!(preview.json["invited"], 1);
    assert_eq!(preview.json["inactive"], 1);
    assert_eq!(
        preview.json["left_out_columns"],
        json!(["password", "org unit path"])
    );
    assert_eq!(preview.json["rows"][0]["name"], "Mei Lin");
    assert_eq!(
        preview.json["rows"][0]["attributes"],
        json!({"team": "data"})
    );
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_org_unit_path_reads_as_the_team_and_values_match_without_case(pool: PgPool) {
    // Onboarding round 9 (platform admin): teams live in Google
    // Workspace's Org Unit Path, which the import left out, and "Data"
    // arrived as a new value beside the "data" on record.
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let plain = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": "email,team\nkira@fernhill.example,data\n", "send_invites": false})),
    )
    .await
    .unwrap();
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.text);
    let file = "First Name [Required],Last Name [Required],Email Address [Required],Org Unit Path [Required],Status [READ ONLY]\n\
                Mei,Lin,mei@fernhill.example,/Engineering/Data,Active\n\
                Arjun,Rao,arjun@fernhill.example,/Engineering/Web/,Active\n\
                Li,Wu,li@fernhill.example,/engineering/web,Active\n\
                Root,User,root@fernhill.example,/,Active\n";
    let preview = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "preview": true, "columns": {"Org Unit Path": "team"}})),
    )
    .await
    .unwrap();
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.json["left_out_columns"], json!([]));
    let teams: Vec<Value> = preview.json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["attributes"].clone())
        .collect();
    assert_eq!(
        teams,
        vec![
            json!({"team": "data"}),
            json!({"team": "Web"}),
            json!({"team": "Web"}),
            json!({}),
        ]
    );
    assert_eq!(preview.json["new_values"], json!(["team: Web"]));
    // A column the file has already cannot take another's name.
    let twice = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": "email,team,ou\nmei@fernhill.example,data,/x\n", "preview": true, "columns": {"ou": "team"}})),
    )
    .await
    .unwrap();
    assert_eq!(twice.status, StatusCode::BAD_REQUEST, "{}", twice.text);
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

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn people_imported_without_invites_are_invited_later_in_one_go(pool: PgPool) {
    let (smtp, mails) = fake_smtp().await.unwrap();
    let app = app_with_mail(&pool, smtp);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let file = "email,name\n\
                arjun@fernhill.example,Arjun Rao\n\
                mei@fernhill.example,Mei Lin\n\
                tomas@fernhill.example,Tomas Berg\n";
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
    assert_eq!(imported.json["invites_sent"], 0);
    assert!(mails.lock().unwrap().is_empty());
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    let arjun = member(&members.json, "arjun@fernhill.example").unwrap();
    assert_eq!(arjun["status"], "invited");
    assert_eq!(arjun["invite_sent_at"], Value::Null);
    assert_ne!(
        member(&members.json, "priya@fernhill.example").unwrap()["status"],
        "invited"
    );

    // Importing the file again says who still has no invite, not "0 to
    // invite".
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
    assert_eq!(again.json["uninvited"], 3);

    // One action sends all three, with the steps the org manager picked.
    let sent = send(
        &app,
        Method::POST,
        "/api/v1/members/invites",
        &priya,
        Some(json!({"setup": "telemetry"})),
    )
    .await
    .unwrap();
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.text);
    assert_eq!(sent.json["sent"], 3);
    assert_eq!(sent.json["not_sent"], 0);
    let received = mails.lock().unwrap().clone();
    assert_eq!(received.len(), 3);
    for mail in &received {
        assert!(mail.contains("Nothing to install"), "{mail}");
        assert!(!mail.contains("brew install tc"), "{mail}");
    }
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    assert_ne!(
        member(&members.json, "mei@fernhill.example").unwrap()["invite_sent_at"],
        Value::Null
    );

    // Nobody is left, so nothing goes out twice; a resend keeps the steps
    // the invite was sent with.
    let twice = send(
        &app,
        Method::POST,
        "/api/v1/members/invites",
        &priya,
        Some(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(twice.json["sent"], 0);
    let arjun_id = arjun["id"].as_str().unwrap();
    let resent = send(
        &app,
        Method::POST,
        &format!("/api/v1/members/{arjun_id}/invite"),
        &priya,
        None,
    )
    .await
    .unwrap();
    assert_eq!(resent.status, StatusCode::OK, "{}", resent.text);
    let received = mails.lock().unwrap().clone();
    assert_eq!(received.len(), 4);
    assert!(received.last().unwrap().contains("Nothing to install"));

    // An invite that asks for the install steps gets them, though the
    // default would not.
    let invited = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &priya,
        Some(json!({"email": "kira@fernhill.example", "setup": "install"})),
    )
    .await
    .unwrap();
    assert_eq!(invited.status, StatusCode::CREATED, "{}", invited.text);
    assert_ne!(invited.json["member"]["invite_sent_at"], Value::Null);
    let received = mails.lock().unwrap().clone();
    assert!(received.last().unwrap().contains("brew install tc"));

    // With no telemetry set up, the organization defaults to install.
    let organization = send(&app, Method::GET, "/api/v1/organization", &priya, None)
        .await
        .unwrap();
    assert_eq!(organization.json["sends_telemetry"], false);
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn without_a_mail_server_a_shown_link_counts_as_invited(pool: PgPool) {
    // Self-hosting without TC_SMTP_URL (onboarding round 8): the org
    // manager passes each link on, so People does not keep saying the
    // person was never invited, and nothing promises an email.
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let me = send(&app, Method::GET, "/api/v1/me", &priya, None)
        .await
        .unwrap();
    assert_eq!(me.json["mail_server"], false, "{}", me.text);
    let file = "email\narjun@fernhill.example\nmei@fernhill.example\n";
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
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    let arjun = member(&members.json, "arjun@fernhill.example").unwrap();
    assert_eq!(arjun["invite_link_shown_at"], Value::Null);
    let arjun_id = arjun["id"].as_str().unwrap().to_owned();
    let shown = send(
        &app,
        Method::POST,
        &format!("/api/v1/members/{arjun_id}/invite"),
        &priya,
        None,
    )
    .await
    .unwrap();
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.text);
    assert_eq!(shown.json["no_mail_server"], true);
    assert_ne!(shown.json["member"]["invite_link_shown_at"], Value::Null);
    assert_eq!(shown.json["member"]["invite_sent_at"], Value::Null);
    // Only Mei is still without her link.
    let again = send(
        &app,
        Method::POST,
        "/api/v1/members/import",
        &priya,
        Some(json!({"csv": file, "preview": true})),
    )
    .await
    .unwrap();
    assert_eq!(again.json["uninvited"], 1, "{}", again.text);
    let all = send(
        &app,
        Method::POST,
        "/api/v1/members/invites",
        &priya,
        Some(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(all.json["no_mail_server"], true);
    assert_eq!(all.json["sent"], 0);
    assert_eq!(all.json["not_sent"], 1);
    // A new invite shows its link at once.
    let invited = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &priya,
        Some(json!({"email": "kira@fernhill.example"})),
    )
    .await
    .unwrap();
    assert_eq!(invited.status, StatusCode::CREATED, "{}", invited.text);
    assert_ne!(invited.json["member"]["invite_link_shown_at"], Value::Null);
}

/// Posts the Sign in button's form for a link token, as a browser does.
async fn press_sign_in(app: &Router, token: &str) -> TestResult<(StatusCode, bool)> {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/sign-in/link")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("token={token}")))?;
    let response = app.clone().oneshot(request).await?;
    let cookie = response.headers().get(header::SET_COOKIE).is_some();
    Ok((response.status(), cookie))
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn without_a_mail_server_the_shown_link_signs_the_person_in_once(pool: PgPool) {
    // Self-hosting without TC_SMTP_URL (onboarding round 9): the shown
    // link only asked for a mail that never came, then said it was sent.
    // Now it is a sign-in link: the Sign in button signs them in, once,
    // and it works for 7 days.
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let invited = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &priya,
        Some(json!({"email": "anna@fernhill.example"})),
    )
    .await
    .unwrap();
    assert_eq!(invited.status, StatusCode::CREATED, "{}", invited.text);
    assert_eq!(invited.json["no_mail_server"], true);
    let url = invited.json["invite_url"].as_str().unwrap();
    let token = url
        .strip_prefix("http://localhost:8080/api/v1/sign-in/link?token=")
        .unwrap();
    let hours: i64 = sqlx::query_scalar(
        "SELECT round(extract(epoch FROM expires_at - created_at) / 3600)::int8 FROM sign_in_links WHERE email = 'anna@fernhill.example'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(hours, 7 * 24);
    // Opening it uses nothing: a mail scanner may open it first.
    let page = send(
        &app,
        Method::GET,
        &format!("/api/v1/sign-in/link?token={token}"),
        "",
        None,
    )
    .await
    .unwrap();
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.text.contains("anna@fernhill.example"), "{}", page.text);
    assert_eq!(
        press_sign_in(&app, token).await.unwrap(),
        (StatusCode::SEE_OTHER, true)
    );
    assert_eq!(
        press_sign_in(&app, token).await.unwrap(),
        (StatusCode::GONE, false)
    );
    let members = send(&app, Method::GET, "/api/v1/members", &priya, None)
        .await
        .unwrap();
    let anna = member(&members.json, "anna@fernhill.example").unwrap();
    assert_eq!(anna["status"], "joined", "{anna}");
    // The invite's own page says it cannot mail a link here.
    let code: String = sqlx::query_scalar("SELECT code FROM invites LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let invite = send(
        &app,
        Method::GET,
        &format!("/api/v1/invites/{code}"),
        "",
        None,
    )
    .await
    .unwrap();
    assert_eq!(invite.json["no_mail_server"], true, "{}", invite.text);
}

/// The token in a link an invite showed.
fn link_token(invited: &Value) -> TestResult<String> {
    let url = invited["invite_url"].as_str().ok_or("no invite_url")?;
    let token = url
        .split_once("?token=")
        .ok_or_else(|| format!("not a sign-in link: {url}"))?
        .1;
    Ok(token.to_owned())
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_shown_invite_link_signs_in_only_its_member_and_ends_with_them(pool: PgPool) {
    // Review of the round-9 fix: a shown link lasts 7 days, so it must not
    // outlive the member it was shown for, nor sign the same address into
    // another organization on the instance.
    let app = app(&pool);
    let priya = organization(&pool, "Fernhill Apps", "priya@fernhill.example")
        .await
        .unwrap();
    let first = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &priya,
        Some(json!({"email": "sam@shared.example"})),
    )
    .await
    .unwrap();
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text);
    let first_token = link_token(&first.json).unwrap();
    let sam = first.json["member"]["id"].as_str().unwrap().to_owned();
    // Showing the link again replaces the first one.
    let again = send(
        &app,
        Method::POST,
        &format!("/api/v1/members/{sam}/invite"),
        &priya,
        None,
    )
    .await
    .unwrap();
    assert_eq!(again.status, StatusCode::OK, "{}", again.text);
    let kept_token = link_token(&again.json).unwrap();
    assert_eq!(
        press_sign_in(&app, &first_token).await.unwrap(),
        (StatusCode::GONE, false)
    );
    // Removed without the service's own removal, so the link survives and
    // only its tie to Sam of Fernhill stands between it and Oakridge.
    sqlx::query("UPDATE people SET removed_at = now() WHERE email = 'sam@shared.example'")
        .execute(&pool)
        .await
        .unwrap();
    let omar = organization(&pool, "Oakridge Tools", "omar@oakridge.example")
        .await
        .unwrap();
    let joined = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &omar,
        Some(json!({"email": "sam@shared.example"})),
    )
    .await
    .unwrap();
    assert_eq!(joined.status, StatusCode::CREATED, "{}", joined.text);
    assert_eq!(
        press_sign_in(&app, &kept_token).await.unwrap(),
        (StatusCode::GONE, false)
    );
    // Oakridge's own link works, once, and signing in drops any other.
    let oakridge_token = link_token(&joined.json).unwrap();
    assert_eq!(
        press_sign_in(&app, &oakridge_token).await.unwrap(),
        (StatusCode::SEE_OTHER, true)
    );
    // Removing a member deletes the links shown for them.
    let lea = send(
        &app,
        Method::POST,
        "/api/v1/members",
        &omar,
        Some(json!({"email": "lea@oakridge.example"})),
    )
    .await
    .unwrap();
    let lea_id = lea.json["member"]["id"].as_str().unwrap().to_owned();
    let removed = send(
        &app,
        Method::DELETE,
        &format!("/api/v1/members/{lea_id}"),
        &omar,
        None,
    )
    .await
    .unwrap();
    assert!(removed.status.is_success(), "{}", removed.text);
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sign_in_links WHERE email = 'lea@oakridge.example'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    assert_eq!(
        press_sign_in(&app, &link_token(&lea.json).unwrap())
            .await
            .unwrap(),
        (StatusCode::GONE, false)
    );
}
