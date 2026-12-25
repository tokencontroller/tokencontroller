//! The docs' quick start for agent managers, run with the real `tc` binary
//! against the real service and the example organization: `tc review`,
//! `tc tag` before submitting, `tc submit`, a second session the same day,
//! a tag after submitting, and a personal rule. The fake service in
//! `tests/tc.rs` answers what tc expects; this one answers what the service
//! says, so a shape that drifts between them fails here before a release.
//! Round 2 of the onboarding simulations found three: `GET /me/context`,
//! the second submit of a day, and a tag before the first submit.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokencontroller_core::NoExtension;
use tokencontroller_server::seed::{emails, ids};
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router, seed};

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The secret key of this test run: made once, never written down.
fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}

fn config(public_url: &str) -> Config {
    Config {
        database_url: "postgres://unused".to_owned(),
        public_url: public_url.to_owned(),
        secret_key: key().to_owned(),
        smtp_url: None,
        smtp_from: None,
        price_table: None,
        rates_refresh: false,
        classifier: None,
    }
}

/// Starts the service on a free local port with the example organization
/// and its built-in price table, as `tokencontroller serve` does. Returns
/// its address.
async fn start(pool: &PgPool) -> TestResult<String> {
    seed::load(pool).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address: SocketAddr = listener.local_addr()?;
    let url = format!("http://{address}");
    let state = AppState::new(pool.clone(), config(&url), Arc::new(NoExtension));
    tokencontroller_server::price_table::load(&state)
        .await
        .map_err(|error| error.to_string())?;
    let app = router(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            eprintln!("the service stopped: {error}");
        }
    });
    Ok(url)
}

/// A token as `tc connect` gets it after the person used the sign-in link.
async fn cli_token(pool: &PgPool, person_id: uuid::Uuid) -> TestResult<String> {
    signed_in(pool, person_id, secret::CLI, "local_tool").await
}

/// A session of the web app, for its session cookie.
async fn browser_session(pool: &PgPool, person_id: uuid::Uuid) -> TestResult<String> {
    signed_in(pool, person_id, secret::SESSION, "browser").await
}

async fn signed_in(
    pool: &PgPool,
    person_id: uuid::Uuid,
    kind: &str,
    client: &str,
) -> TestResult<String> {
    let token = secret::generate(kind, key())?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, person_id, client, expires_at) VALUES ($1, $2, $3, now() + interval '1 day')",
    )
    .bind(&token.hash)
    .bind(person_id)
    .bind(client)
    .execute(pool)
    .await?;
    Ok(token.token)
}

/// Mara's machine: a home folder, the storefront repository, and Claude
/// Code session files written as the agent writes them.
struct Machine {
    dir: tempfile::TempDir,
    service: String,
    token: String,
}

impl Machine {
    fn new(service: String, token: String) -> TestResult<Self> {
        let machine = Self {
            dir: tempfile::tempdir()?,
            service,
            token,
        };
        let git = machine.storefront().join(".git");
        std::fs::create_dir_all(&git)?;
        std::fs::write(
            git.join("config"),
            "[remote \"origin\"]\n\turl = git@github.com:kestrel/storefront.git\n",
        )?;
        Ok(machine)
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn storefront(&self) -> PathBuf {
        self.dir.path().join("work").join("storefront")
    }

    /// A Claude Code session of one call on Sonnet 4.5 a few minutes ago,
    /// signed in to the team's Claude organization: 1,000 input tokens,
    /// $0.01 at the example organization's price.
    fn session(&self, id: &str, minutes_ago: i64) -> TestResult<()> {
        self.session_on(id, minutes_ago, "main")
    }

    /// [`Machine::session`] on a branch.
    fn session_on(&self, id: &str, minutes_ago: i64, branch: &str) -> TestResult<()> {
        let at = OffsetDateTime::now_utc()
            .checked_sub(time::Duration::minutes(minutes_ago))
            .ok_or("no such time")?
            .format(&Rfc3339)?;
        let cwd = self.storefront().display().to_string();
        let lines = [
            json!({"type": "attachment", "sessionId": id, "timestamp": at,
                   "attachment": {"type": "credential_org", "organizationUuid": "kestrel-team"}}),
            json!({"type": "user", "sessionId": id, "timestamp": at, "cwd": cwd, "gitBranch": branch,
                   "message": {"role": "user", "content": "Tidy the cart page"}}),
            json!({"type": "assistant", "sessionId": id, "timestamp": at, "cwd": cwd, "gitBranch": branch,
                   "requestId": format!("req_{id}"),
                   "message": {"id": format!("msg_{id}"), "model": "claude-sonnet-4-5",
                               "usage": {"input_tokens": 1000, "output_tokens": 0}}}),
        ];
        let file = self
            .home()
            .join(".claude/projects/-work-storefront")
            .join(format!("{id}.jsonl"));
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(file, text.join("\n"))?;
        Ok(())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tc"));
        command
            .args(args)
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("TC_HOME", self.dir.path().join("tc"))
            .env("TC_URL", &self.service)
            .env("TC_TOKEN", &self.token)
            .env("TZ", "UTC")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("APPDATA")
            .env_remove("TC_TAGS")
            .env_remove("TC_PROJECT")
            .env_remove("TC_FEATURE")
            .env_remove("TC_SIGNALS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// Runs tc on its own thread, so the service keeps answering, and returns
/// what it printed. A failure names the command and what tc said.
async fn tc(machine: &Arc<Machine>, args: &[&str]) -> TestResult<String> {
    let mut command = machine.command(args);
    let shown = args.join(" ");
    let output = tokio::task::spawn_blocking(move || command.output()).await??;
    let stdout = String::from_utf8(output.stdout)?;
    if !output.status.success() {
        return Err(format!(
            "tc {shown} failed: {}{stdout}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(stdout)
}

async fn tc_json(machine: &Arc<Machine>, args: &[&str]) -> TestResult<Value> {
    Ok(serde_json::from_str(&tc(machine, args).await?)?)
}

/// The service's own answer, with the person's token.
async fn service_get(machine: &Machine, path: &str) -> TestResult<Value> {
    let url = format!("{}/api/v1{path}", machine.service);
    let token = machine.token.clone();
    let text = tokio::task::spawn_blocking(move || -> TestResult<String> {
        let mut response = ureq::get(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .call()?;
        Ok(response.body_mut().read_to_string()?)
    })
    .await??;
    Ok(serde_json::from_str(&text)?)
}

/// Posts to the service from the web app, with a session cookie.
async fn service_post(service: &str, session: &str, path: &str, body: Value) -> TestResult<Value> {
    let url = format!("{service}/api/v1{path}");
    let cookie = format!("tc_session={session}");
    let text = tokio::task::spawn_blocking(move || -> TestResult<String> {
        let mut response = ureq::post(&url).header("Cookie", &cookie).send_json(body)?;
        Ok(response.body_mut().read_to_string()?)
    })
    .await??;
    Ok(serde_json::from_str(&text)?)
}

/// The session's messages as the service has them.
async fn service_messages(machine: &Machine, session: &str) -> TestResult<Vec<Value>> {
    let list = service_get(machine, &format!("/messages?session_id={session}")).await?;
    Ok(list
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// How many of Mara's messages the submission that ends today covers.
async fn submitted_today(machine: &Machine) -> TestResult<u64> {
    let today = OffsetDateTime::now_utc().date().to_string();
    let list = service_get(machine, "/submissions").await?;
    let covering: Vec<u64> = list
        .as_array()
        .ok_or("no list")?
        .iter()
        .filter(|submission| submission.get("person") == Some(&json!(emails::MARA)))
        .filter(|submission| submission.get("to") == Some(&json!(today)))
        .filter_map(|submission| submission.get("messages").and_then(Value::as_u64))
        .collect();
    match covering.as_slice() {
        [one] => Ok(*one),
        _ => Err(format!("not one submission up to today: {list}").into()),
    }
}

fn sessions(review: &Value) -> Vec<Value> {
    review
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn session_of<'a>(review: &'a [Value], id: &str) -> Option<&'a Value> {
    review
        .iter()
        .find(|session| session.get("session_id") == Some(&json!(id)))
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_quick_start_works_against_the_real_service(pool: PgPool) {
    let url = start(&pool).await.unwrap();
    let token = cli_token(&pool, ids::MARA).await.unwrap();
    let machine = Arc::new(Machine::new(url, token).unwrap());
    machine.session("qs-1", 30).unwrap();

    // tc reads the organization's context: who Mara is, its prices.
    let status = tc_json(&machine, &["status", "--json"]).await.unwrap();
    assert_eq!(status["organization"], "Kestrel Digital", "{status}");
    assert_eq!(status["person"], emails::MARA, "{status}");

    // tc review: the session, priced from the organization's price table.
    let review = tc_json(&machine, &["review", "--json"]).await.unwrap();
    let listed = sessions(&review);
    assert_eq!(listed.len(), 1, "{review}");
    assert_eq!(listed[0]["status"], "open");
    assert_eq!(listed[0]["cost"], "0.01", "{review}");
    let number = listed[0]["number"].as_i64().unwrap().to_string();

    // tc tag before the first submit: kept on the machine, sent with it.
    let tagged = tc(&machine, &["tag", &number, "feature=KD-1"])
        .await
        .unwrap();
    assert!(tagged.contains("KD-1"), "{tagged}");

    // tc submit: the session, its feature and the submission arrive.
    let submitted = tc_json(&machine, &["submit", "--json"]).await.unwrap();
    assert_eq!(submitted["submitted"], 1, "{submitted}");
    let messages = service_messages(&machine, "qs-1").await.unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(
        messages[0]["parts"][0]["tags"]["feature"], "KD-1",
        "{messages:?}"
    );
    assert_eq!(messages[0]["submitted"], "submitted", "{messages:?}");
    // The machine and the service price it the same.
    assert_eq!(messages[0]["contract"], "claude-team", "{messages:?}");
    let cost = messages[0]["cost"].as_str().unwrap();
    assert_eq!(
        cost.trim_end_matches('0').trim_end_matches('.'),
        "0.01",
        "{messages:?}"
    );
    let review = tc_json(&machine, &["review", "--all", "--json"])
        .await
        .unwrap();
    assert_eq!(sessions(&review)[0]["status"], "submitted", "{review}");

    let first_count = submitted_today(&machine).await.unwrap();

    // A second session the same day is open, and submitting it works.
    machine.session("qs-2", 5).unwrap();
    let review = tc_json(&machine, &["review", "--json"]).await.unwrap();
    let open = sessions(&review);
    assert_eq!(open.len(), 1, "{review}");
    assert_eq!(open[0]["session_id"], "qs-2");
    let export = tc(&machine, &["export", "--csv"]).await.unwrap();
    let late_row = export.lines().find(|line| line.contains("qs-2")).unwrap();
    assert!(late_row.contains(",open,"), "{late_row}");
    let submitted = tc_json(&machine, &["submit", "--json"]).await.unwrap();
    assert_eq!(submitted["submitted"], 1, "{submitted}");
    let messages = service_messages(&machine, "qs-2").await.unwrap();
    assert_eq!(messages[0]["submitted"], "submitted", "{messages:?}");
    let review = tc_json(&machine, &["review", "--all", "--json"])
        .await
        .unwrap();
    for session in sessions(&review) {
        assert_eq!(session["status"], "submitted", "{review}");
    }
    // One submission covers today, and the late session is in it.
    assert_eq!(
        submitted_today(&machine).await.unwrap(),
        first_count.checked_add(1).unwrap()
    );

    // A tag after submitting counts at once, and tc submit submits the
    // window again with it.
    let review = tc_json(&machine, &["review", "--all", "--json"])
        .await
        .unwrap();
    let first = session_of(&sessions(&review), "qs-1").cloned().unwrap();
    let number = first["number"].as_i64().unwrap().to_string();
    tc(&machine, &["tag", &number, "feature=KD-2"])
        .await
        .unwrap();
    let messages = service_messages(&machine, "qs-1").await.unwrap();
    assert_eq!(
        messages[0]["parts"][0]["tags"]["feature"], "KD-2",
        "{messages:?}"
    );
    let review = tc_json(&machine, &["review", "--json"]).await.unwrap();
    assert_eq!(sessions(&review).len(), 1, "{review}");
    tc(&machine, &["submit"]).await.unwrap();
    let review = tc_json(&machine, &["review", "--json"]).await.unwrap();
    assert!(sessions(&review).is_empty(), "{review}");

    // Nothing new: the service says so, and tc says there was nothing to
    // add.
    let again = tc(&machine, &["submit"]).await.unwrap();
    assert_eq!(again.trim(), "submitted · nothing to add");

    // A personal rule goes to the service and comes back in the context.
    tc(
        &machine,
        &["rules", "add", r"branch matches ^(KD-\d+) feature=$1"],
    )
    .await
    .unwrap();
    let rules = tc_json(&machine, &["rules", "--json"]).await.unwrap();
    let personal = rules["rules"].as_array().unwrap();
    assert!(
        personal
            .iter()
            .any(|rule| rule["pattern"] == r"^(?P<key>KD-\d+)" || rule["pattern"] == r"^(KD-\d+)"),
        "{rules}"
    );
}

/// What tc reads from the service's context is what the service sent: one
/// call to `GET /me/context`, read with tc's own reader, for every person
/// of the example organization.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn every_example_person_s_context_reads(pool: PgPool) {
    let url = start(&pool).await.unwrap();
    for person in [ids::NADIA, ids::PRIYA, ids::MARA, ids::TOM, ids::OLA] {
        let token = cli_token(&pool, person).await.unwrap();
        let machine = Arc::new(Machine::new(url.clone(), token).unwrap());
        let status = tc_json(&machine, &["status", "--json"]).await.unwrap();
        assert_eq!(status["organization"], "Kestrel Digital", "{status}");
        let rules = tc_json(&machine, &["rules", "--json"]).await.unwrap();
        assert!(rules["organization"].is_array(), "{rules}");
    }
}

/// One session, two paths: tc folds it on the machine with the context the
/// service sends, the service folds it after the submit, and both split it
/// the same way from the same rules. Mara is an agent manager, so she may
/// view no feature, yet the rules find KD-1 and KD-2 for her: the
/// organization's rule made in the web app (`KD-\d+` on the branch, the
/// key found) and the shipped rule on a feature key in the branch, which
/// reads `kd-2-cart` as KD-2. Round 9 of the onboarding simulations found
/// tc saying "no rule matched" where the service said KD-12.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn tc_and_the_service_split_a_session_alike(pool: PgPool) {
    let url = start(&pool).await.unwrap();
    let nadia = browser_session(&pool, ids::NADIA).await.unwrap();
    let rule = service_post(
        &url,
        &nadia,
        "/rules",
        json!({"name": "ticket in branch", "signal": "branch", "pattern": r"KD-\d+", "tag_name": "feature"}),
    )
    .await
    .unwrap();
    assert_eq!(rule["tag_name"], "feature", "{rule}");
    let token = cli_token(&pool, ids::MARA).await.unwrap();
    let machine = Arc::new(Machine::new(url, token).unwrap());
    machine.session_on("two-1", 30, "KD-1-login").unwrap();
    machine.session_on("two-2", 20, "kd-2-cart").unwrap();
    machine.session_on("two-3", 10, "main").unwrap();

    let review = tc_json(&machine, &["review", "--json"]).await.unwrap();
    let listed = sessions(&review);
    let by = |id: &str| session_of(&listed, id).cloned().unwrap();
    // The contract rule of the example organization runs too.
    let named = |id: &str| {
        by(id)["assigned_by"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(named("two-1").ends_with(", ticket in branch"), "{review}");
    assert!(named("two-2").ends_with(", key in branch"), "{review}");
    assert_eq!(by("two-3")["assigned_by"], "no rule matched", "{review}");
    let rules = tc(&machine, &["rules"]).await.unwrap();
    assert!(
        rules.contains("ticket in branch → feature: the key found"),
        "{rules}"
    );

    tc_json(&machine, &["submit", "--json"]).await.unwrap();
    for id in ["two-1", "two-2", "two-3"] {
        let local = by(id);
        let messages = service_messages(&machine, id).await.unwrap();
        assert_eq!(messages.len(), 1, "{messages:?}");
        let service = &messages[0]["parts"];
        let splits = local["splits"].as_array().unwrap();
        assert_eq!(
            splits.len(),
            service.as_array().unwrap().len(),
            "{id}: {local} {service}"
        );
        for (mine, theirs) in splits.iter().zip(service.as_array().unwrap()) {
            assert_eq!(
                mine["tags"].get("feature"),
                theirs["tags"].get("feature"),
                "{id}: {local} {service}"
            );
        }
        let cost = messages[0]["cost"].as_str().unwrap();
        assert_eq!(local["cost"].as_str().unwrap(), cost, "{id}");
    }
    let features: Vec<Value> = ["two-1", "two-2"]
        .iter()
        .map(|id| by(id)["splits"][0]["tags"]["feature"].clone())
        .collect();
    assert_eq!(features, [json!("KD-1"), json!("KD-2")]);
}
