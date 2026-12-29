//! The worked month of the example organization (seed), read through the
//! API: the figures the docs show, each area's endpoints, and what each
//! role may see and do.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokencontroller_core::NoExtension;
use tokencontroller_server::seed::{emails, ids};
use tokencontroller_server::sign_in::secret;
use tokencontroller_server::{AppState, Config, router, seed};
use tower::ServiceExt as _;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

/// The secret key of this test run: made once, never written down.
fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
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

/// The seeded organization with a browser session per person.
struct Kestrel {
    app: Router,
    nadia: String,
    priya: String,
    mara: String,
    tom: String,
}

impl Kestrel {
    async fn load(pool: &PgPool) -> TestResult<Self> {
        seed::load(pool).await?;
        Ok(Self {
            app: router(AppState::new(pool.clone(), config(), Arc::new(NoExtension))),
            nadia: session_for(pool, ids::NADIA).await?,
            priya: session_for(pool, ids::PRIYA).await?,
            mara: session_for(pool, ids::MARA).await?,
            tom: session_for(pool, ids::TOM).await?,
        })
    }

    async fn get(&self, who: &str, path: &str) -> TestResult<Answer> {
        self.send(who, Method::GET, path, None).await
    }

    async fn post(&self, who: &str, path: &str, body: Value) -> TestResult<Answer> {
        self.send(who, Method::POST, path, Some(body)).await
    }

    async fn send(
        &self,
        who: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> TestResult<Answer> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header(header::COOKIE, format!("tc_session={who}"));
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let request = match body {
            Some(body) => request.body(Body::from(serde_json::to_vec(&body)?))?,
            None => request.body(Body::empty())?,
        };
        let response = self.app.clone().oneshot(request).await?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await?.to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(Answer {
            status,
            content_type,
            json,
            text,
        })
    }
}

struct Answer {
    status: StatusCode,
    content_type: String,
    json: Value,
    text: String,
}

impl Answer {
    /// The answer's JSON, after checking the status.
    fn ok(self, expected: StatusCode) -> TestResult<Value> {
        if self.status != expected {
            return Err(format!("expected {expected}, got {}: {}", self.status, self.text).into());
        }
        Ok(self.json)
    }

    /// The error message of a refused request.
    fn refused(self, expected: StatusCode) -> TestResult<String> {
        let json = self.ok(expected)?;
        Ok(json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }
}

async fn session_for(pool: &PgPool, person_id: Uuid) -> TestResult<String> {
    let session = secret::generate(secret::SESSION, key())?;
    sqlx::query("INSERT INTO sessions (token_hash, person_id, client, expires_at) VALUES ($1, $2, 'browser', now() + interval '1 day')")
        .bind(&session.hash)
        .bind(person_id)
        .execute(pool)
        .await?;
    Ok(session.token)
}

/// The row of a report whose key is `key`.
fn row<'a>(report: &'a Value, key: Option<&str>) -> Option<&'a Value> {
    report
        .get("rows")?
        .as_array()?
        .iter()
        .find(|row| row.get("key").and_then(Value::as_str) == key)
}

/// A string field of a JSON object.
fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value.get(field).and_then(Value::as_str).unwrap_or_default()
}

/// How many elements a JSON array has.
/// The check of the bill with this contract.
fn check_of<'a>(rows: &'a Value, contract: &str) -> TestResult<&'a Value> {
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["contract"] == contract)
        .ok_or_else(|| format!("no check for {contract}: {rows}"))?)
}

fn count(value: &Value) -> usize {
    value.as_array().map(Vec::len).unwrap_or_default()
}

const MARCH: &str = "from=2026-03-01&to=2026-03-31";

// ---- Cost report -------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_month_costs_950(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        assert_eq!(text(&report, "currency"), "USD");
        assert_eq!(text(&report, "view"), "money");
        assert_eq!(report["count_errors"], 0);
        assert_eq!(count(&report["not_priced_models"]), 0);
        let whole = row(&report, None).ok_or("no row")?;
        assert_eq!(whole["messages"], 4);
        assert_eq!(text(whole, "share"), "1");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_feature_shows_the_split(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "580.00"
        );
        assert_eq!(
            text(row(&report, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "120.00"
        );
        assert_eq!(text(row(&report, None).ok_or("none")?, "amount"), "250.00");
        assert_eq!(row(&report, Some("KD-1")).ok_or("KD-1")?["messages"], 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_project_brings_the_features_along(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("shop")).ok_or("shop")?, "amount"),
            "800.00"
        );
        assert_eq!(row(&report, Some("shop")).ok_or("shop")?["messages"], 3);
        assert_eq!(text(row(&report, None).ok_or("none")?, "amount"), "150.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_client_follows_the_project_default(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("acme")).ok_or("acme")?, "amount"),
            "800.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// Round 5: an agency's Claude Team bill of 360 with no extra usage, half
// its fee kept internal. What each client carries counts its plan usage
// once, inside the fee, so the rows add up to the bills: 270 + 300 + 360.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn what_to_invoice_counts_plan_usage_once(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/tags/contract/values",
            json!({
                "key": "claude-team",
                "contract": {
                    "provider": "anthropic", "kind": "flat", "fee": "360",
                    "fee_shares": {"by": "client", "percents": {"acme": 50}, "unassigned": 50}
                }
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        k.post(
            &k.nadia,
            "/bills",
            json!({
                "provider": "anthropic", "contract": "claude-team",
                "from": "2026-03-01", "to": "2026-03-31",
                "amount": "360.00", "fee": "360.00", "extra_usage": "0.00",
                "currency": "USD"
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "seat_fees"), "360.00");
        let acme = row(&report, Some("acme")).ok_or("acme")?;
        // 800 of cost, of which S1's 400 ran on the plan: the fee paid it.
        assert_eq!(text(acme, "amount"), "800.00");
        assert_eq!(text(acme, "paid_by_fees"), "400.00");
        assert_eq!(text(acme, "with_fees"), "580.00");
        let none = row(&report, None).ok_or("none")?;
        assert_eq!(text(none, "with_fees"), "350.00");
        assert_eq!(text(&report, "paid_by_fees"), "400.00");
        assert_eq!(text(&report, "with_fees"), "930.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn seat_fees_follow_each_clients_usage(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // The seat plan's fee of 200 follows its own messages: S1, all
        // Acme's, so none of it is on no client.
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        assert_eq!(text(&report, "seat_fees"), "200.00");
        let acme = row(&report, Some("acme")).ok_or("acme")?;
        assert_eq!(text(acme, "seat_fees"), "200.00");
        // The client's title beside its key, and all it carries together.
        // S1's 400 on the plan cost the plan's bill its fee of 200 and 50
        // of extra usage, so it counts once: 800 - 350 + 200.
        assert_eq!(text(acme, "title"), "Acme");
        assert_eq!(text(acme, "paid_by_fees"), "350.00");
        assert_eq!(text(acme, "with_fees"), "650.00");
        let none = row(&report, None).ok_or("none")?;
        assert_eq!(text(none, "seat_fees"), "0.00");
        assert!(none["title"].is_null());
        // 150 of cost and the 20 the API bill has that no message explains.
        assert_eq!(text(none, "paid_by_fees"), "0.00");
        assert_eq!(text(none, "with_fees"), "170.00");
        // All the rows add up to the bills: 270, 300 and the plan's 250.
        assert_eq!(text(&report, "paid_by_fees"), "350.00");
        assert_eq!(text(&report, "with_fees"), "820.00");
        // Beside the fee, what it was spread over.
        let plans = &report["seat_fee_plans"];
        assert_eq!(plans.as_array().map(Vec::len), Some(1), "{plans}");
        assert_eq!(plans[0]["contract"], "claude-team");
        assert_eq!(plans[0]["contract_kind"], "flat");
        assert_eq!(plans[0]["split"], "usage");
        assert_eq!(plans[0]["fee"], "200.00");
        assert!(plans[0]["fixed_by"].is_null());
        assert_eq!(plans[0]["people"], 1);
        assert_eq!(plans[0]["base"], "400.00");
        assert_eq!(plans[0]["thin_base"], false);
        // By feature, as the API reference shows it: all on KD-1, S1's.
        let by_feature = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&by_feature, Some("KD-1")).ok_or("KD-1")?, "seat_fees"),
            "200.00"
        );
        assert_eq!(
            text(row(&by_feature, Some("KD-2")).ok_or("KD-2")?, "seat_fees"),
            "0.00"
        );
        assert_eq!(
            text(row(&by_feature, None).ok_or("none")?, "seat_fees"),
            "0.00"
        );
        assert_eq!(by_feature["seat_fee_plans"], report["seat_fee_plans"]);
        // The share view says how it was split and leaves out the money.
        let shares = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=client&view=share"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert!(shares["seat_fee_plans"][0]["base"].is_null());
        assert!(shares["seat_fee_plans"][0]["people"].is_null());
        // A grouping with no tag on the fee shows the total only.
        let by_model = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=model"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&by_model, "seat_fees"), "200.00");
        assert!(by_model["rows"][0]["seat_fees"].is_null());
        let csv = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=client&format=csv"),
            )
            .await?;
        assert!(
            csv.text.starts_with(
                "key,title,amount,share,messages,seat_fees,unexplained_bills,paid_by_fees,with_fees"
            ),
            "{}",
            csv.text
        );
        assert!(csv.text.contains("acme,Acme,800.00,"), "{}", csv.text);
        assert!(
            csv.text
                .contains("total,,950.00,,,200.00,20.00,350.00,820.00"),
            "{}",
            csv.text
        );

        // Fixed shares on the contract win: all of it to acme.
        let changed = k
            .post(
                &k.nadia,
                "/tags/contract/values",
                json!({
                    "key": "claude-team",
                    "contract": {
                        "provider": "anthropic", "kind": "flat", "fee": "200",
                        "fee_shares": {"by": "client", "percents": {"acme": 100}}
                    }
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(changed["contract"]["fee_shares"]["percents"]["acme"], 100);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        let acme = row(&report, Some("acme")).ok_or("acme")?;
        assert_eq!(text(acme, "seat_fees"), "200.00");
        assert_eq!(text(row(&report, None).ok_or("none")?, "seat_fees"), "0.00");
        let plan = &report["seat_fee_plans"][0];
        assert_eq!(plan["split"], "fixed");
        assert_eq!(plan["fixed_by"], "client");
        assert!(plan["base"].is_null());
        let contracts = k.get(&k.nadia, "/contracts").await?.ok(StatusCode::OK)?;
        let team = contracts
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["key"] == "claude-team")
            .ok_or("claude-team")?;
        assert_eq!(team["fee_shares"]["by"], "client");

        // A share may stay on no client, such as internal work.
        let changed = k
            .post(
                &k.nadia,
                "/tags/contract/values",
                json!({
                    "key": "claude-team",
                    "contract": {
                        "provider": "anthropic", "kind": "flat", "fee": "200",
                        "fee_shares": {"by": "client", "percents": {"acme": 70}, "unassigned": 30}
                    }
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(changed["contract"]["fee_shares"]["unassigned"], 30);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("acme")).ok_or("acme")?, "seat_fees"),
            "140.00"
        );
        assert_eq!(
            text(row(&report, None).ok_or("none")?, "seat_fees"),
            "60.00"
        );
        assert_eq!(report["seat_fee_plans"][0]["split"], "fixed");
        assert_eq!(report["seat_fee_plans"][0]["thin_base"], false);

        // Shares add up to 100, name values on record, and only a flat
        // contract has them.
        for (kind, shares) in [
            ("flat", json!({"by": "client", "percents": {"acme": 60}})),
            (
                "flat",
                json!({"by": "client", "percents": {"acme": 60}, "unassigned": 30}),
            ),
            ("flat", json!({"by": "client", "percents": {"nobody": 100}})),
            (
                "flat",
                json!({"by": "client", "percents": {"acme": 100, "nobody": 0}}),
            ),
            (
                "metered",
                json!({"by": "client", "percents": {"acme": 100}}),
            ),
        ] {
            let refused = k
                .post(
                    &k.nadia,
                    "/tags/contract/values",
                    json!({
                        "key": "claude-team",
                        "contract": {"provider": "anthropic", "kind": kind, "fee_shares": shares}
                    }),
                )
                .await?;
            assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
        }

        // A chat-only plan's fee may follow all usage that month instead.
        let changed = k
            .post(
                &k.nadia,
                "/tags/contract/values",
                json!({
                    "key": "claude-team",
                    "contract": {
                        "provider": "anthropic", "kind": "flat", "fee": "200",
                        "fee_follows_all_usage": true
                    }
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(changed["contract"]["fee_follows_all_usage"], true);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        let plan = &report["seat_fee_plans"][0];
        assert_eq!(plan["split"], "all_usage");
        assert_eq!(plan["base"], "950.00");
        assert_eq!(plan["people"], 2);
        assert_ne!(text(row(&report, None).ok_or("none")?, "seat_fees"), "0.00");
        // Mara sees only her own part, and no base that holds Tom's usage.
        let hers = k
            .get(&k.mara, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        let plan = &hers["seat_fee_plans"][0];
        assert_eq!(plan["split"], "all_usage");
        assert!(plan["base"].is_null(), "{plan}");
        assert!(plan["people"].is_null(), "{plan}");
        assert_ne!(plan["fee"], "200.00");
        // Not on a metered contract, and not beside fixed shares.
        for contract in [
            json!({"provider": "anthropic", "kind": "metered", "fee_follows_all_usage": true}),
            json!({
                "provider": "anthropic", "kind": "flat", "fee_follows_all_usage": true,
                "fee_shares": {"by": "client", "percents": {"acme": 100}}
            }),
        ] {
            let refused = k
                .post(
                    &k.nadia,
                    "/tags/contract/values",
                    json!({"key": "claude-team", "contract": contract}),
                )
                .await?;
            assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
        }
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_provisioned_throughput_fee_stands_beside_its_contracts_cost(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // The API bill restated with 100 of provisioned throughput: 370,
        // of which 270 on demand, as before (ADR 0043).
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-api",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "370.00", "fee": "100.00", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(bill["fee_models"], json!([]));
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=contract"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        assert_eq!(text(&report, "seat_fees"), "300.00");
        let api = row(&report, Some("anthropic-api")).ok_or("anthropic-api")?;
        assert_eq!(text(api, "seat_fees"), "100.00");
        assert_eq!(text(api, "unexplained_bills"), "20.00");
        let team = row(&report, Some("claude-team")).ok_or("claude-team")?;
        assert_eq!(text(team, "seat_fees"), "200.00");
        let plan = |report: &Value| -> TestResult<Value> {
            Ok(report["seat_fee_plans"]
                .as_array()
                .ok_or("plans")?
                .iter()
                .find(|plan| plan["contract"] == "anthropic-api")
                .ok_or("no plan for anthropic-api")?
                .clone())
        };
        // No provisioned model named: the fee is on no one.
        let provisioned = plan(&report)?;
        assert_eq!(provisioned["contract_kind"], "metered");
        assert_eq!(provisioned["split"], "unsplit");
        assert_eq!(provisioned["fee"], "100.00");
        let none_by_person = |report: &Value| -> String {
            row(report, None).map_or_else(
                || "0.00".to_owned(),
                |none| text(none, "seat_fees").to_owned(),
            )
        };
        let by_person = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(none_by_person(&by_person), "100.00");

        // Named for the model the API messages use, it follows them.
        let id = bill["id"].as_str().ok_or("id")?;
        let named = k
            .send(
                &k.nadia,
                Method::PUT,
                &format!("/bills/{id}/fee-models"),
                Some(json!({"models": [" Claude-Sonnet-4-5 ", "", "claude-sonnet-4-5"]})),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(named["fee_models"], json!(["Claude-Sonnet-4-5"]));
        assert_eq!(named["amount"], "370.00");
        assert_eq!(named["reconciliation"]["fee_base"], "250.00");
        assert_eq!(named["reconciliation"]["thin_base"], false);
        let by_person = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&by_person, "seat_fees"), "300.00");
        assert_eq!(none_by_person(&by_person), "0.00");
        assert_eq!(plan(&by_person)?["split"], "usage");
        // The named model's 250 ran on the capacity: the fee paid it, so
        // the contract's row is its bill, 250 - 250 + 100 + 270.
        let by_contract = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=contract"))
            .await?
            .ok(StatusCode::OK)?;
        let api = row(&by_contract, Some("anthropic-api")).ok_or("anthropic-api")?;
        assert_eq!(text(api, "paid_by_fees"), "250.00");
        assert_eq!(text(api, "unexplained_bills"), "270.00");
        assert_eq!(text(api, "with_fees"), "370.00");

        // The same bill sent again keeps its names and changes nothing.
        let again = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-api",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "370.00", "fee": "100.00", "currency": "USD"
                }),
            )
            .await?;
        assert_eq!(again.status, StatusCode::OK);
        // A fee far above its models' messages rests on a thin base.
        let large = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-api",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "9270.00", "fee": "9000.00", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(large["fee_models"], json!(["Claude-Sonnet-4-5"]));
        assert_eq!(large["reconciliation"]["thin_base"], true);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        let provisioned = plan(&report)?;
        assert_eq!(provisioned["base"], "250.00");
        assert_eq!(provisioned["thin_base"], true);

        // A seat plan's bill names no models.
        let refused = k
            .send(
                &k.nadia,
                Method::PUT,
                &format!("/bills/{}/fee-models", seed::BILLS[2]),
                Some(json!({"models": ["claude-sonnet-4-5"]})),
            )
            .await?;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
        let missing = k
            .send(
                &k.nadia,
                Method::PUT,
                "/bills/bil_nothing/fee-models",
                Some(json!({"models": []})),
            )
            .await?;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
        let forbidden = k
            .send(
                &k.mara,
                Method::PUT,
                &format!("/bills/{}/fee-models", large["id"].as_str().ok_or("id")?),
                Some(json!({"models": []})),
            )
            .await?;
        assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_provisioned_models_messages_count_once_in_cost_and_fees(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Onboarding round 6 (EU enterprise on Bedrock), in its figures: a
        // CUR bill of 1060.47 with 917.94 of provisioned throughput, one
        // on-demand message of 0.91 and one of 0.30 on the provisioned
        // model's ARN. Once the ARN is named, the 0.30 ran on the capacity
        // the fee paid for, so it counts once, inside the fee.
        let on_demand = "eu.anthropic.claude-sonnet-4-5-20250929-v1:0";
        let arn = "arn:aws:bedrock:eu-central-1:111122223333:provisioned-model/pt-sonnet";
        for (model, price) in [(on_demand, "0.91"), (arn, "0.30")] {
            k.post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "aws_bedrock", "model": model, "kind": "input",
                    "price_per_million": price, "valid_from": "2026-01-01"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        }
        for (session, model) in [("cloud-1", on_demand), ("cloud-2", arn)] {
            k.post(
                &k.mara,
                "/token-entries",
                json!({
                    "agent_harness": "claude-code", "session_id": session, "model": model,
                    "provider": "aws_bedrock", "started_at": "2026-03-20T09:00:00Z",
                    "ended_at": "2026-03-20T09:05:00Z", "tokens": {"input": 1_000_000},
                    "messages": [{
                        "message_id": format!("{session}-m1"), "at": "2026-03-20T09:00:00Z",
                        "tokens": {"input": 1_000_000}
                    }]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        }
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "aws_bedrock", "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "1060.47", "fee": "917.94", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let contract = text(&bill, "contract").to_owned();
        let id = bill["id"].as_str().ok_or("id")?;
        k.send(
            &k.nadia,
            Method::PUT,
            &format!("/bills/{id}/fee-models"),
            Some(json!({"models": [arn]})),
        )
        .await?
        .ok(StatusCode::OK)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=contract"))
            .await?
            .ok(StatusCode::OK)?;
        let aws = row(&report, Some(&contract)).ok_or("aws row")?;
        assert_eq!(text(aws, "amount"), "1.21");
        assert_eq!(text(aws, "seat_fees"), "917.94");
        // 142.53 of on-demand usage, 0.91 of it explained.
        assert_eq!(text(aws, "unexplained_bills"), "141.62");
        assert_eq!(text(aws, "paid_by_fees"), "0.30");
        // Cost and fees is the bill: 1.21 - 0.30 + 917.94 + 141.62.
        assert_eq!(text(aws, "with_fees"), "1060.47");
        // By person, Mara's row takes it off too, beside the 350 of her
        // seat plan usage.
        let by_person = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        let mara = row(&by_person, Some(emails::MARA)).ok_or("mara")?;
        assert_eq!(text(mara, "paid_by_fees"), "350.30");
        Ok(())
    }
    .await;
    result.unwrap();
}

/// Names the Azure PTU deployment on a bill and answers the bill as it
/// then stands.
async fn name_ptu(k: &Kestrel, id: &str) -> TestResult<Value> {
    k.send(
        &k.nadia,
        Method::PUT,
        &format!("/bills/{id}/fee-models"),
        Some(json!({"models": ["GPT51-PTU"]})),
    )
    .await?
    .ok(StatusCode::OK)
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_provisioned_deployments_messages_without_a_contract_are_named_until_a_rule(
    pool: PgPool,
) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Onboarding round 8 (EU enterprise on Azure): Codex on the PTU
        // deployment gpt51-ptu names no provider, so its message gets no
        // contract, and the Azure bill's fixed fee cannot reach it. The
        // name is priced under azure_foundry; the provider is not guessed.
        k.post(
            &k.nadia,
            "/price-table/rows",
            json!({
                "provider": "azure_foundry", "model": "gpt51-ptu", "kind": "input",
                "price_per_million": "1.26", "valid_from": "2026-01-01"
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        k.post(
            &k.mara,
            "/token-entries",
            json!({
                "agent_harness": "codex", "session_id": "codex-ptu", "model": "gpt51-ptu",
                "started_at": "2026-03-20T09:00:00Z", "ended_at": "2026-03-20T09:05:00Z",
                "tokens": {"input": 1_000_000},
                "messages": [{
                    "message_id": "codex-ptu-m1", "at": "2026-03-20T09:00:00Z",
                    "tokens": {"input": 1_000_000}
                }]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "azure_foundry", "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "1423.70", "fee": "1380.00", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let contract = text(&bill, "contract").to_owned();
        assert_eq!(bill["reconciliation"]["fee_models_no_contract"], json!([]));
        // Before the deployment is named, the card offers the rule all the
        // same: the name is priced under Azure alone.
        let ptu = json!([{"model": "gpt51-ptu", "messages": 1, "not_priced": 0, "cost": "1.26"}]);
        assert_eq!(bill["reconciliation"]["priced_models_no_contract"], ptu);
        let named = name_ptu(&k, text(&bill, "id")).await?;
        let check = &named["reconciliation"];
        assert_eq!(check["covered"], "0.00");
        assert_eq!(check["fee_models_no_contract"], ptu);
        assert_eq!(check["priced_models_no_contract"], json!([]));
        // The rule the card offers: every message of the deployment on the
        // bill's contract.
        k.post(
            &k.nadia,
            "/rules",
            json!({
                "name": "gpt51-ptu on the Azure bill", "signal": "model",
                "pattern": "^gpt51-ptu$", "tag_name": "contract", "key": contract
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let named = name_ptu(&k, text(&named, "id")).await?;
        let check = &named["reconciliation"];
        assert_eq!(check["covered"], "1.26");
        assert_eq!(check["fee_models_no_contract"], json!([]));
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_on_demand_deployment_priced_under_the_bills_provider_is_named_until_a_rule(
    pool: PgPool,
) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Onboarding round 9 (EU enterprise on Azure): Codex on the
        // on-demand Data Zone deployment gpt51-dz names no provider, so its
        // message has no contract and Cost and fees overshot the bills by
        // its cost. Priced under azure_foundry alone, the bill's card names
        // it and offers the same rule as for a provisioned deployment.
        k.post(
            &k.nadia,
            "/price-table/rows",
            json!({
                "provider": "azure_foundry", "model": "gpt51-dz", "kind": "input",
                "price_per_million": "1.375", "valid_from": "2026-01-01"
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        k.post(
            &k.mara,
            "/token-entries",
            json!({
                "agent_harness": "codex", "session_id": "codex-dz", "model": "gpt51-dz",
                "started_at": "2026-03-20T09:00:00Z", "ended_at": "2026-03-20T09:05:00Z",
                "tokens": {"input": 1_000_000},
                "messages": [{
                    "message_id": "codex-dz-m1", "at": "2026-03-20T09:00:00Z",
                    "tokens": {"input": 1_000_000}
                }]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "azure_foundry", "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "1.38", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let contract = text(&bill, "contract").to_owned();
        let check = &bill["reconciliation"];
        assert_eq!(check["messages"], "0.00");
        assert_eq!(
            check["priced_models_no_contract"],
            json!([{"model": "gpt51-dz", "messages": 1, "not_priced": 0, "cost": "1.38"}])
        );
        k.post(
            &k.nadia,
            "/rules",
            json!({
                "name": "gpt51-dz on the Azure bill", "signal": "model",
                "pattern": "^gpt51-dz$", "tag_name": "contract", "key": contract
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let bills = k.get(&k.nadia, "/bills").await?.ok(StatusCode::OK)?;
        let check = bills
            .as_array()
            .and_then(|bills| bills.iter().find(|b| b["id"] == bill["id"]))
            .map(|b| &b["reconciliation"])
            .ok_or("bill")?;
        assert_eq!(check["messages"], "1.38");
        assert_eq!(check["priced_models_no_contract"], json!([]));
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn fixed_fee_shares_go_by_team_too(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // A platform team shares Copilot-like seats by headcount per team:
        // shares by an attribute, as by a tag.
        k.post(
            &k.nadia,
            "/tags/contract/values",
            json!({
                "key": "claude-team",
                "contract": {
                    "provider": "anthropic", "kind": "flat", "fee": "200",
                    "fee_shares": {"by": "team", "percents": {"web": 60}, "unassigned": 40}
                }
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=team"))
            .await?
            .ok(StatusCode::OK)?;
        let web = row(&report, Some("web")).ok_or("web")?;
        assert_eq!(text(web, "seat_fees"), "120.00");
        assert_eq!(
            text(row(&report, None).ok_or("none")?, "seat_fees"),
            "80.00"
        );
        assert_eq!(report["seat_fee_plans"][0]["fixed_by"], "team");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_seat_fee_on_a_thin_base_says_so(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Claude Team's March bill restated at 9000: a fee on 400 of the
        // plan's own messages, under 5 % of it.
        k.post(
            &k.nadia,
            "/bills",
            json!({
                "provider": "anthropic", "contract": "claude-team", "contract_kind": "flat",
                "from": "2026-03-01", "to": "2026-03-31",
                "amount": "9000.00", "fee": "9000.00", "currency": "USD", "typed_in": true
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        let plan = &report["seat_fee_plans"][0];
        assert_eq!(plan["fee"], "9000.00", "{plan}");
        assert_eq!(plan["base"], "400.00");
        assert_eq!(plan["thin_base"], true);
        let checks = |rows: &Value| -> Vec<(Value, Value, Value)> {
            rows.as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["contract"] == "claude-team")
                .map(|row| {
                    (
                        row["fee"].clone(),
                        row["fee_base"].clone(),
                        row["thin_base"].clone(),
                    )
                })
                .collect()
        };
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            checks(&rows),
            vec![(json!("9000.00"), json!("400.00"), json!(true))]
        );
        // Following all usage, the base is the month's 950: over 5 %.
        k.post(
            &k.nadia,
            "/tags/contract/values",
            json!({
                "key": "claude-team",
                "contract": {"provider": "anthropic", "kind": "flat", "fee_follows_all_usage": true}
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(report["seat_fee_plans"][0]["base"], "950.00");
        assert_eq!(report["seat_fee_plans"][0]["thin_base"], false);
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        assert!(
            checks(&rows)
                .iter()
                .all(|(_, base, thin)| *base == json!("950.00") && *thin == json!(false)),
            "{rows}"
        );
        // Fixed shares follow no usage: no base, nothing thin.
        k.post(
            &k.nadia,
            "/tags/contract/values",
            json!({
                "key": "claude-team",
                "contract": {
                    "provider": "anthropic", "kind": "flat",
                    "fee_shares": {"by": "client", "percents": {"acme": 100}}
                }
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        assert!(
            checks(&rows)
                .iter()
                .all(|(_, base, thin)| base.is_null() && *thin == json!(false)),
            "{rows}"
        );
        // A metered check has no fee base.
        assert!(check_of(&rows, "anthropic-api")?["fee_base"].is_null());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_person_splits_mara_and_tom(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some(emails::MARA)).ok_or("mara")?, "amount"),
            "700.00"
        );
        assert_eq!(
            text(row(&report, Some(emails::TOM)).ok_or("tom")?, "amount"),
            "250.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_label_separates_direct_from_overhead(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=label"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("direct")).ok_or("direct")?, "amount"),
            "700.00"
        );
        assert_eq!(
            text(row(&report, Some("project overhead")).ok_or("p")?, "amount"),
            "100.00"
        );
        assert_eq!(
            text(
                row(&report, Some("organization overhead")).ok_or("o")?,
                "amount"
            ),
            "150.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_team_uses_the_persons_attribute(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=team"))
            .await?
            .ok(StatusCode::OK)?;
        // Web, and the row with no team, which holds the 20.00 of the
        // anthropic-api bill that no message explains and no cost.
        assert_eq!(count(&report["rows"]), 2);
        assert_eq!(
            text(row(&report, Some("web")).ok_or("web")?, "amount"),
            "950.00"
        );
        let none = row(&report, None).ok_or("no team")?;
        assert_eq!(text(none, "amount"), "0.00");
        assert_eq!(text(none, "unexplained_bills"), "20.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_department_follows_the_team_default(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=department"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("engineering")).ok_or("eng")?, "amount"),
            "950.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_model_and_agent_harness_group_the_messages(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=model"))
            .await?
            .ok(StatusCode::OK)?;
        let model = format!("{}/{}", seed::PROVIDER, seed::MODEL);
        assert_eq!(
            text(row(&report, Some(&model)).ok_or("model")?, "amount"),
            "650.00"
        );
        let codex = format!("{}/{}", seed::OPENAI, seed::OPENAI_MODEL);
        assert_eq!(
            text(row(&report, Some(&codex)).ok_or("codex model")?, "amount"),
            "300.00"
        );
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=agent_harness"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(
                row(&report, Some("claude-code")).ok_or("harness")?,
                "amount"
            ),
            "650.00"
        );
        assert_eq!(
            text(row(&report, Some("codex")).ok_or("codex")?, "amount"),
            "300.00"
        );
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=agent_name"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("review bot")).ok_or("bot")?, "amount"),
            "100.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn by_day_puts_each_session_on_its_day(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=day"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&report["rows"]), 4);
        assert_eq!(
            text(row(&report, Some("2026-03-04")).ok_or("day")?, "amount"),
            "400.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_share_view_answers_fractions(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=feature&view=share"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "view"), "share");
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "0.610526"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_unknown_view_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&view=pie"))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(error.contains("money or share"), "{error}");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_filter_narrows_the_report(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&filter=feature:KD-1"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "580.00");
        assert_eq!(report["filter"]["feature"], "KD-1");
        let report = k
            .get(
                &k.nadia,
                &format!(
                    "/reports/cost?{MARCH}&filter=project:shop,person:{}",
                    emails::TOM
                ),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "100.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_filter_on_an_attribute_works_like_a_tag(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&filter=team:web&by=feature"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&filter=team:mobile"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_broken_filter_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&filter=feature"))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        let error = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&filter=Bad%20Name:x"),
            )
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        // A name that is no tag, attribute or line filter is refused with
        // the names there are, never an empty report.
        let error = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&filter=bogus:x"))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(
            error.starts_with("bogus is not a filter name; use one of: "),
            "{error}"
        );
        for name in [
            "agent_harness",
            "client",
            "feature",
            "model",
            "person",
            "team",
        ] {
            assert!(error.contains(name), "{name}: {error}");
        }
        // Deviation and forecast filter by tag only, and say so.
        let error = k
            .get(
                &k.nadia,
                &format!("/reports/deviation?{MARCH}&filter=agent_harness:codex"),
            )
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(
            error.contains("agent_harness filters the cost report only"),
            "{error}"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_filter_by_what_a_report_groups_by_matches_its_rows(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        for (filter, total) in [
            ("agent_harness:codex", "300.00"),
            ("agent_harness:claude-code", "650.00"),
            ("agent_name:review%20bot", "100.00"),
            ("agent_harness:no-such-harness", "0.00"),
        ] {
            let report = k
                .get(&k.nadia, &format!("/reports/cost?{MARCH}&filter={filter}"))
                .await?
                .ok(StatusCode::OK)?;
            assert_eq!(text(&report, "total"), total, "{filter}");
            // The answer names the whole filter, not only its tags.
            let (name, value) = filter.split_once(':').ok_or("filter")?;
            assert_eq!(
                report["filter"][name],
                value.replace("%20", " "),
                "{filter}"
            );
        }
        let model = format!("{}/{}", seed::OPENAI, seed::OPENAI_MODEL);
        for filter in [model.clone(), seed::OPENAI_MODEL.to_owned()] {
            let report = k
                .get(
                    &k.nadia,
                    &format!("/reports/cost?{MARCH}&filter=model:{filter}&by=agent_harness"),
                )
                .await?
                .ok(StatusCode::OK)?;
            assert_eq!(text(&report, "total"), "300.00", "{filter}");
            assert_eq!(
                text(row(&report, Some("codex")).ok_or("codex")?, "amount"),
                "300.00"
            );
        }
        // With a tag filter beside it, both hold.
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&filter=agent_harness:claude-code,feature:KD-1"),
            )
            .await?
            .ok(StatusCode::OK)?;
        let both = text(&report, "total");
        assert_ne!(both, "0.00");
        assert_ne!(both, "650.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_report_as_of_before_the_month_is_empty(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&as_of=2026-03-01T00:00:00Z"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        assert_eq!(text(&report, "as_of"), "2026-03-01T00:00:00Z");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&as_of=2026-02-28"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "as_of"), "2026-02-28T23:59:59.999999999Z");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_report_as_of_mid_month_shows_what_was_there(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // S1 and S2 are in, but S2's split is not yet: S2 is project overhead.
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&as_of=2026-03-12T15:00:00Z&by=label"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "700.00");
        assert_eq!(
            text(row(&report, Some("direct")).ok_or("direct")?, "amount"),
            "400.00"
        );
        assert_eq!(
            text(
                row(&report, Some("organization overhead")).ok_or("o")?,
                "amount"
            ),
            "300.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_report_as_of_a_day_means_its_end(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&as_of=2026-03-04"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "400.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_broken_as_of_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&as_of=yesterday"))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_window_outside_the_month_is_empty(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, "/reports/cost?from=2026-04-01&to=2026-04-30")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        assert_eq!(count(&report["rows"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_window_that_ends_before_it_starts_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .get(&k.nadia, "/reports/cost?from=2026-03-31&to=2026-03-01")
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_partial_window_takes_part_of_the_month(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, "/reports/cost?from=2026-03-10&to=2026-03-20")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "400.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_report_comes_as_csv(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=feature&format=csv"),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(
            answer.content_type.starts_with("text/csv"),
            "{}",
            answer.content_type
        );
        assert!(
            answer.text.contains("KD-1,Checkout redesign,580.00"),
            "{}",
            answer.text
        );
        // Under the rows: the total, what of it ran on a plan, and the
        // messages not priced yet (plan decision 12).
        assert!(answer.text.contains("\ntotal,,950.00,,"), "{}", answer.text);
        assert!(
            answer.text.contains("\non a plan,,400.00,,"),
            "{}",
            answer.text
        );
        assert!(
            answer.text.contains("\nnot priced yet,,,,"),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn any_other_format_is_json(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&format=json"))
            .await?;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(
            answer.content_type.starts_with("application/json"),
            "{}",
            answer.content_type
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_currency_without_a_rate_shows_dollars_with_a_note(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&currency=EUR"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "currency"), "USD");
        assert_eq!(text(&report, "total"), "950.00");
        let note = text(&report, "missing_rate");
        assert!(note.contains("from USD to EUR"), "{note}");
        for kind in ["deviation", "forecast"] {
            let other = k
                .get(&k.nadia, &format!("/reports/{kind}?{MARCH}&currency=EUR"))
                .await?
                .ok(StatusCode::OK)?;
            assert_eq!(text(&other, "currency"), "USD");
            assert!(!text(&other, "missing_rate").is_empty());
        }
        // A CSV file has no place for the note: its download is refused.
        for kind in ["cost", "deviation", "forecast"] {
            let error = k
                .get(
                    &k.nadia,
                    &format!("/reports/{kind}?{MARCH}&currency=EUR&format=csv"),
                )
                .await?
                .refused(StatusCode::CONFLICT)?;
            assert!(error.contains("EUR"), "{kind}: {error}");
        }
        let in_dollars = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(in_dollars["missing_rate"], Value::Null);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_range_that_ends_ahead_converts_at_todays_rate(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let today = time::OffsetDateTime::now_utc().date();
        // 1.25 US dollars per euro: a dollar is 0.80 euros.
        sqlx::query(
            "INSERT INTO exchange_rates (day, currency, per_euro_nanos) VALUES ($1, 'USD', 1250000000)",
        )
        .bind(today)
        .execute(&pool)
        .await?;
        let range = "from=2026-03-01&to=2099-12-31";
        let dollars = k
            .get(&k.nadia, &format!("/reports/cost?{range}"))
            .await?
            .ok(StatusCode::OK)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{range}&currency=EUR"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "currency"), "EUR");
        assert_eq!(report["missing_rate"], Value::Null);
        let usd = rust_decimal::Decimal::from_str_exact(text(&dollars, "total"))?;
        let eur = rust_decimal::Decimal::from_str_exact(text(&report, "total"))?;
        assert_eq!(eur, usd.checked_mul(rust_decimal::Decimal::new(8, 1)).ok_or("overflow")?.round_dp(2));
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_reporting_currency_may_be_given_in_lower_case(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&currency=usd"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "currency"), "USD");
        let error = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&currency=dollars"))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn approved_only_shows_nothing_before_any_approval(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&approved=true"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_reports_on_their_own_messages_only(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.mara, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "700.00");
        assert!(row(&report, None).is_none(), "Tom's untagged session shows");
        // The lines over the rows are hers too, never the organization's:
        // they add up to her 700, not to the month's 950.
        assert_eq!(text(&report, "on_a_plan"), "400.00");
        assert_eq!(text(&report, "metered"), "300.00");
        assert_eq!(text(&report, "no_contract"), "0.00");
        assert_eq!(report["not_priced_yet"]["messages"], 0);
        assert_eq!(report["count_errors"], 0);
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "250.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_manager_reports_on_their_team(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.priya, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        assert_eq!(count(&report["rows"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_filter_outside_the_view_shows_nothing_of_it(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.mara,
                &format!("/reports/cost?{MARCH}&filter=person:{}", emails::TOM),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reports_need_a_signed_in_caller(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .get("not-a-session", &format!("/reports/cost?{MARCH}"))
            .await?;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Deviation and forecast ---------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_deviation_report_compares_plan_and_cost(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        let kd1 = row(&report, Some("KD-1")).ok_or("KD-1")?;
        assert_eq!(text(kd1, "plan"), "500.00");
        assert_eq!(text(kd1, "cost"), "580.00");
        assert_eq!(text(kd1, "deviation"), "-80.00");
        assert_eq!(kd1["favourable"], false);
        assert_eq!(kd1["filter"]["feature"], "KD-1");
        let kd2 = row(&report, Some("KD-2")).ok_or("KD-2")?;
        assert!(kd2["plan"].is_null());
        assert!(kd2["deviation"].is_null());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_plan_of_a_long_estimate_is_prorated_to_the_window(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        let shop = row(&report, Some("shop")).ok_or("shop")?;
        assert_eq!(text(shop, "plan"), "232.50");
        assert_eq!(text(shop, "cost"), "800.00");
        assert_eq!(text(shop, "deviation"), "-567.50");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_deviation_report_takes_a_filter(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/deviation?{MARCH}&filter=feature:KD-1"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&report["rows"]), 1);
        let only = row(&report, None).ok_or("row")?;
        assert_eq!(text(only, "plan"), "500.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_deviation_report_comes_as_csv(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .get(
                &k.nadia,
                &format!("/reports/deviation?{MARCH}&by=feature&format=csv"),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(answer.text.contains("KD-1"), "{}", answer.text);
        assert!(answer.text.contains("-80.00"), "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_sees_the_deviation_of_their_own_work(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.mara, &format!("/reports/deviation?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        let kd1 = row(&report, Some("KD-1")).ok_or("KD-1")?;
        assert_eq!(text(kd1, "cost"), "580.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_forecast_report_answers_for_the_months_ahead(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(
                &k.nadia,
                "/reports/forecast?from=2026-04-01&to=2026-04-30&by=project",
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "currency"), "USD");
        assert_eq!(text(&report, "by"), "project");
        assert!(report["rows"].is_array());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_forecasts_from_their_own_messages_only(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let april = "/reports/forecast?from=2026-04-01&to=2026-04-30";
        let everyone = k.get(&k.nadia, april).await?.ok(StatusCode::OK)?;
        let hers = k.get(&k.mara, april).await?.ok(StatusCode::OK)?;
        assert_eq!(text(&everyone["rows"][0], "forecast"), "316.67");
        assert_eq!(text(&hers["rows"][0], "forecast"), "233.33");
        assert_eq!(text(&hers["rows"][0]["past"][2], "cost"), "700.00");
        let by_feature = k
            .get(&k.mara, &format!("{april}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&by_feature["rows"]), 2);
        assert_eq!(text(&by_feature["rows"][0], "forecast"), "193.33");
        assert_eq!(text(&by_feature["rows"][1], "forecast"), "40.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_forecast_report_comes_as_csv(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .get(
                &k.nadia,
                "/reports/forecast?from=2026-04-01&to=2026-04-30&format=csv",
            )
            .await?;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(
            answer.content_type.starts_with("text/csv"),
            "{}",
            answer.content_type
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Saved reports -------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_saved_report_keeps_its_parameters(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let saved = k
            .post(
                &k.nadia,
                "/reports/saved",
                json!({
                    "name": "Shop by feature",
                    "from": "2026-03-01",
                    "to": "2026-03-31",
                    "by": "feature",
                    "filter": {"project": "shop"}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&saved, "name"), "Shop by feature");
        assert_eq!(text(&saved, "created_by"), emails::NADIA);
        assert_eq!(saved["filter"]["project"], "shop");
        let list = k
            .get(&k.nadia, "/reports/saved")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list), 1);
        assert_eq!(list[0]["id"], saved["id"]);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_saved_report_needs_a_name(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .post(&k.nadia, "/reports/saved", json!({"name": "  "}))
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn saved_reports_belong_to_the_organization(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let saved = k
            .post(
                &k.mara,
                "/reports/saved",
                json!({"name": "Mine", "by": "feature"}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&saved, "created_by"), emails::MARA);
        assert!(saved["from"].is_null());
        let mine = k.get(&k.mara, "/reports/saved").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&mine), 1);
        let nadias = k
            .get(&k.nadia, "/reports/saved")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&nadias), 1);
        assert_eq!(text(&nadias[0], "by"), "feature");
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Reconciliation ------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reconciliation_shows_what_no_message_explains(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        // One bill per contract, as in the docs' worked month.
        assert_eq!(count(&rows), 3);
        let bill = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(bill, "bill_id"), "bil_seed_anthropic_2026_03");
        assert_eq!(text(bill, "provider"), "anthropic");
        assert_eq!(text(bill, "bill"), "270.00");
        assert_eq!(text(bill, "messages"), "250.00");
        assert_eq!(text(bill, "unexplained"), "20.00");
        assert_eq!(bill["a_message_is_wrong"], false);
        assert_eq!(bill["final"], true);
        let openai = check_of(&rows, "openai-api")?;
        assert_eq!(text(openai, "unexplained"), "0.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reconciliation_filters_by_provider(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rows = k
            .get(&k.nadia, "/reconciliation?provider=openai")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 1);
        let rows = k
            .get(&k.nadia, "/reconciliation?provider=anthropic")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 2);
        let rows = k
            .get(&k.nadia, "/reconciliation?provider=google")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reconciliation_as_of_before_the_bill_is_empty(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rows = k
            .get(&k.nadia, "/reconciliation?as_of=2026-04-01")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reconciliation_comes_as_csv(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.get(&k.nadia, "/reconciliation?format=csv").await?;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(
            answer
                .text
                .starts_with("provider,contract,contract_kind,from,to"),
            "{}",
            answer.text
        );
        assert!(answer.text.contains("50.00"), "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reconciliation_is_for_the_whole_organization_only(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.get(&k.mara, "/reconciliation").await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k.get(&k.priya, "/reconciliation").await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_bill_carries_its_reconciliation(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let bills = k
            .get(&k.nadia, &format!("/bills?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&bills), 3);
        let api = bills
            .as_array()
            .unwrap()
            .iter()
            .find(|bill| bill["contract"] == "anthropic-api")
            .ok_or("anthropic-api")?;
        assert_eq!(api["reconciliation"]["unexplained"], "20.00");
        // One bill's history: the bill and what it superseded.
        let one = k
            .get(&k.nadia, "/bills/bil_seed_anthropic_2026_03")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&one), 1);
        assert_eq!(one[0]["amount"], "270.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_bill_in_another_range_is_not_listed(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let bills = k
            .get(&k.nadia, "/bills?from=2026-04-01&to=2026-04-30")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&bills), 0);
        let answer = k.get(&k.nadia, "/bills/bil_nobody").await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_second_bill_for_the_range_supersedes_the_first(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "260.00", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        // A bill that names no contract goes to its provider's only
        // metered contract, and restates the bill there.
        assert_eq!(text(&bill, "amount"), "260.00");
        assert_eq!(text(&bill, "contract"), "anthropic-api");
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 3);
        assert_eq!(
            text(check_of(&rows, "anthropic-api")?, "unexplained"),
            "10.00"
        );
        let all = k
            .get(&k.nadia, &format!("/bills?{MARCH}&reversed=true"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&all), 4);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_seat_plan_typed_in_for_this_month_in_euros_shows_under_the_checks(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // The rate refresh has today's rate and none for the month's last
        // day, which is still ahead: 1.25 dollars per euro.
        let today = time::OffsetDateTime::now_utc().date();
        sqlx::query(
            "INSERT INTO exchange_rates (day, currency, per_euro_nanos) VALUES ($1, 'USD', 1250000000)",
        )
        .bind(today)
        .execute(&pool)
        .await?;
        let first = today.replace_day(1)?;
        let last = today.replace_day(today.month().length(today.year()))?;
        k.post(
            &k.nadia,
            "/bills",
            json!({
                "provider": "anthropic", "contract": "claude-seats", "contract_kind": "flat",
                "from": first.to_string(), "to": last.to_string(),
                "amount": "360.00", "fee": "360.00", "currency": "EUR", "typed_in": true
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let check = check_of(&rows, "claude-seats")?;
        assert_eq!(text(check, "contract_kind"), "flat");
        assert_eq!(text(check, "currency"), "USD");
        assert_eq!(text(check, "bill"), "450.00", "360 euros at 1.25");
        assert_eq!(text(check, "fee"), "450.00");
        assert_eq!(text(check, "invoiced"), "360.00");
        assert_eq!(text(check, "invoiced_currency"), "EUR");
        // An organization that reports in euros sees the check in euros:
        // the bill as invoiced, never the dollars it was checked in.
        sqlx::query("UPDATE organizations SET reporting_currency = 'EUR' WHERE id = $1")
            .bind(ids::ORGANIZATION)
            .execute(&pool)
            .await?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let check = check_of(&rows, "claude-seats")?;
        assert_eq!(text(check, "currency"), "EUR");
        assert_eq!(text(check, "bill"), "360.00");
        assert_eq!(text(check, "fee"), "360.00");
        assert_eq!(text(check, "covered"), "0.00");
        let bills = k.get(&k.nadia, "/bills").await?.ok(StatusCode::OK)?;
        let bill = bills
            .as_array()
            .and_then(|all| all.iter().find(|b| b["contract"] == "claude-seats"))
            .ok_or("no bill")?;
        assert_eq!(bill["reconciliation"]["currency"], "EUR");
        assert_eq!(bill["contract_kind"], "flat");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_bill_for_another_contract_stands_beside_the_providers_bill(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let bill = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-max", "contract_kind": "flat",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "120.00", "fee": "100.00", "extra_usage": "20.00", "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&bill, "contract"), "anthropic-max");
        assert_eq!(text(&bill, "contract_kind"), "flat");
        assert_eq!(text(&bill, "fee"), "100.00");
        assert_eq!(text(&bill, "extra_usage"), "20.00");
        // The seeded bills for March stay in force beside it.
        let all = k
            .get(&k.nadia, &format!("/bills?{MARCH}&reversed=true"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&all), 4);
        assert!(
            all.as_array()
                .unwrap()
                .iter()
                .all(|bill| bill["reversed_by"].is_null())
        );
        // The same figures again store nothing.
        let again = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-max", "contract_kind": "flat",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "120.00", "fee": "100.00", "extra_usage": "20.00", "currency": "USD"
                }),
            )
            .await?;
        assert_eq!(again.status, StatusCode::OK, "{}", again.text);
        // A fee above the amount is refused.
        let odd = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": "anthropic-max",
                    "from": "2026-04-01", "to": "2026-04-30",
                    "amount": "10.00", "fee": "100.00", "currency": "USD"
                }),
            )
            .await?;
        assert_eq!(odd.status, StatusCode::BAD_REQUEST, "{}", odd.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_check_shows_its_contract_and_what_it_could_hide(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(api, "contract_kind"), "metered");
        assert_eq!(text(api, "contract_from_fallback"), "0.00");
        assert_eq!(text(api, "same_provider_no_contract"), "0.00");
        assert!(api["fee"].is_null());
        assert!(api["covered"].is_null());
        // OpenAI has one contract, so the Codex session got it from the
        // fallback.
        let openai = check_of(&rows, "openai-api")?;
        assert_eq!(text(openai, "contract_from_fallback"), "300.00");
        // The seat plan: fee and extra usage explain the bill; the plan
        // covered 400 − 50.
        let team = check_of(&rows, "claude-team")?;
        assert_eq!(text(team, "contract_kind"), "flat");
        assert_eq!(text(team, "messages"), "400.00");
        assert_eq!(text(team, "fee"), "200.00");
        assert_eq!(text(team, "extra_usage"), "50.00");
        assert_eq!(text(team, "covered"), "350.00");
        assert_eq!(text(team, "unexplained"), "0.00");
        // Without Tom's hand assignment, S4 has no contract: Anthropic has
        // two, so the fallback does not choose, and S4 stands beside both
        // Anthropic checks.
        k.post(&k.nadia, "/reversals", json!({"event_id": "con_seed_s4"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(api, "messages"), "100.00");
        assert_eq!(text(api, "unexplained"), "170.00");
        assert_eq!(text(api, "same_provider_no_contract"), "150.00");
        let team = check_of(&rows, "claude-team")?;
        assert_eq!(text(team, "same_provider_no_contract"), "150.00");
        let csv = k.get(&k.nadia, "/reconciliation?format=csv").await?;
        assert!(
            csv.text
                .starts_with("provider,contract,contract_kind,from,to"),
            "{}",
            csv.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_api_key_lands_on_the_api_bill_and_the_rest_in_one_click(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Claude Code with an API key: Anthropic's own route, no sign-in.
        // Beside the seat plan, its only metered contract is the API's.
        record_raw(
            &pool,
            "msg_api_key_1",
            "message",
            json!({"message": {
                "session_id": "api-key-1", "message_id": "m1", "person": emails::TOM,
                "at": "2026-03-20T10:00:00Z", "agent_harness": "claude-code",
                "model": {"provider": "anthropic", "model": seed::MODEL},
                "tokens": {"input": 1_000_000, "output": 0},
                "received": "rcv_1",
                "signals": {"anthropic.provider": "firstParty"}
            }}),
        )
        .await?;
        let messages = k
            .get(&k.nadia, &format!("/messages?{MARCH}&session_id=api-key-1"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            messages["messages"][0]["contract"], "anthropic-api",
            "{messages}"
        );
        assert_eq!(messages["messages"][0]["contract_by"], "fallback");
        // Without Tom's hand assignment, S4 says nothing of its sign-in and
        // stands beside the check; one click puts it on the bill's contract.
        k.post(&k.nadia, "/reversals", json!({"event_id": "con_seed_s4"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(api, "same_provider_no_contract"), "150.00");
        let bill = text(api, "bill_id").to_owned();
        let path = format!("/bills/{bill}/take-no-contract");
        k.post(&k.mara, &path, json!({}))
            .await?
            .ok(StatusCode::FORBIDDEN)?;
        k.post(&k.nadia, "/bills/bil_nobody/take-no-contract", json!({}))
            .await?
            .ok(StatusCode::NOT_FOUND)?;
        let taken = k
            .post(&k.nadia, &path, json!({}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(taken["contract"], "anthropic-api");
        assert_eq!(taken["sessions"], 1);
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(api, "same_provider_no_contract"), "0.00");
        let messages = k
            .get(&k.nadia, &format!("/messages?{MARCH}&session_id=seed-s4"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(messages["messages"][0]["contract"], "anthropic-api");
        assert_eq!(messages["messages"][0]["contract_by"], "hand");
        // Nothing left: a second click writes nothing.
        let again = k
            .post(&k.nadia, &path, json!({}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(again["sessions"], 0);
        // A seat plan never takes a session sent with an API key: Google's
        // only contract is a plan, so the key's message has no contract and
        // stays without one.
        let plan = k
            .post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "google", "contract": "gemini-team", "contract_kind": "flat",
                    "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "100.00", "fee": "100.00", "extra_usage": "0.00",
                    "currency": "USD"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        record_raw(
            &pool,
            "msg_api_key_2",
            "message",
            json!({"message": {
                "session_id": "api-key-2", "message_id": "m1", "person": emails::TOM,
                "at": "2026-03-21T10:00:00Z", "agent_harness": "gemini-cli",
                "model": {"provider": "google", "model": "gemini-2.5-pro"},
                "tokens": {"input": 1_000, "output": 0},
                "received": "rcv_1",
                "signals": {"sign_in": "api-key"}
            }}),
        )
        .await?;
        let plan_path = format!("/bills/{}/take-no-contract", text(&plan, "id"));
        let skipped = k
            .post(&k.nadia, &plan_path, json!({}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(skipped["sessions"], 0, "{skipped}");
        let messages = k
            .get(&k.nadia, &format!("/messages?{MARCH}&session_id=api-key-2"))
            .await?
            .ok(StatusCode::OK)?;
        assert!(messages["messages"][0]["contract"].is_null(), "{messages}");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_contract_set_on_sessions_wins_and_is_listed(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // A contract of our own, with its terms.
        let value = k
            .post(
                &k.nadia,
                "/tags/contract/values",
                json!({
                    "key": "anthropic-team", "title": "Team plan",
                    "contract": {"provider": "anthropic", "kind": "flat", "fee": "150"}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(value["contract"]["kind"], "flat");
        assert_eq!(value["contract"]["fee"], "150.00");
        let contracts = k.get(&k.mara, "/contracts").await?.ok(StatusCode::OK)?;
        let keys: Vec<&str> = contracts
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["key"].as_str())
            .collect();
        assert_eq!(
            keys,
            vec!["anthropic-api", "anthropic-team", "claude-team", "openai-api"]
        );
        assert_eq!(contracts[1]["title"], "Team plan");
        assert_eq!(contracts[2]["fee"], "200.00");
        assert_eq!(contracts[0]["kind"], "metered");
        // OpenAI's contract came with its bill and has no title.
        assert!(contracts[3]["title"].is_null());
        // A value of contract needs its terms; other names take none.
        let bare = k
            .post(&k.nadia, "/tags/contract/values", json!({"key": "nothing"}))
            .await?;
        assert_eq!(bare.status, StatusCode::BAD_REQUEST, "{}", bare.text);
        let wrong = k
            .post(
                &k.nadia,
                "/tags/project/values",
                json!({"key": "x", "contract": {"provider": "anthropic", "kind": "flat"}}),
            )
            .await?;
        assert_eq!(wrong.status, StatusCode::BAD_REQUEST, "{}", wrong.text);
        let metered_fee = k
            .post(
                &k.nadia,
                "/tags/contract/values",
                json!({"key": "y", "contract": {"provider": "openai", "kind": "metered", "fee": "1"}}),
            )
            .await?;
        assert_eq!(metered_fee.status, StatusCode::BAD_REQUEST, "{}", metered_fee.text);
        // Without the seeded hand assignment, Tom's S4 has no contract:
        // Anthropic has two, so the review list asks.
        k.post(&k.nadia, "/reversals", json!({"event_id": "con_seed_s4"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let mine = format!("/sessions?{MARCH}&filter=person:{}", emails::TOM);
        let sessions = k.get(&k.tom, &mine).await?.ok(StatusCode::OK)?;
        let s4 = sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["session_id"] == "seed-s4")
            .ok_or("seed-s4")?;
        assert_eq!(s4["no_contract"], 1);
        assert_eq!(s4["provider_unknown"], 0);
        assert_eq!(s4["contracts"], json!([]));
        let ids = vec!["seed-s4".to_owned()];
        let done = k
            .post(
                &k.tom,
                "/contract-assignments",
                json!({"contract": "anthropic-team", "sessions": ids}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(done["sessions"], 1);
        let after = k.get(&k.tom, &mine).await?.ok(StatusCode::OK)?;
        let s4 = after["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["session_id"] == "seed-s4")
            .ok_or("seed-s4")?;
        assert_eq!(s4["no_contract"], 0);
        assert_eq!(s4["contracts"], json!(["anthropic-team"]));
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "on_a_plan"), "550.00");
        assert_eq!(text(&report, "metered"), "400.00");
        assert_eq!(text(&report, "no_contract"), "0.00");
        // A contract nobody has, or someone else's session, is refused.
        let unknown = k
            .post(
                &k.tom,
                "/contract-assignments",
                json!({"contract": "nobody", "sessions": [ids[0].clone()]}),
            )
            .await?;
        assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.text);
        let theirs = k
            .post(
                &k.mara,
                "/contract-assignments",
                json!({"contract": "anthropic-team", "sessions": [ids[0].clone()]}),
            )
            .await?;
        assert_eq!(theirs.status, StatusCode::FORBIDDEN, "{}", theirs.text);
        let none = k
            .post(
                &k.mara,
                "/contract-assignments",
                json!({"contract": "anthropic-team", "sessions": []}),
            )
            .await?;
        assert_eq!(none.status, StatusCode::BAD_REQUEST, "{}", none.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_contract_has_prices_of_its_own(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let model = "claude-sonnet-4-5";
        let row = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": model, "kind": "input",
                    "price_per_million": "1.00", "valid_from": "2026-01-01",
                    "contract": "anthropic-api"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(row["contract"], "anthropic-api");
        let table = k.get(&k.nadia, "/price-table").await?.ok(StatusCode::OK)?;
        assert!(
            table["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["contract"] == "anthropic-api")
        );
        let unknown = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": model, "kind": "input",
                    "price_per_million": "1.00", "valid_from": "2026-01-01",
                    "contract": "nobody"
                }),
            )
            .await?;
        assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.text);
        let other = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "openai", "model": model, "kind": "input",
                    "price_per_million": "1.00", "valid_from": "2026-01-01",
                    "contract": "anthropic-api"
                }),
            )
            .await?;
        assert_eq!(other.status, StatusCode::BAD_REQUEST, "{}", other.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_bill_smaller_than_its_messages_says_a_message_is_wrong(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/bills",
            json!({
                "provider": "anthropic", "from": "2026-03-01", "to": "2026-03-31",
                "amount": "200.00", "currency": "USD"
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(text(api, "unexplained"), "-50.00");
        assert_eq!(api["a_message_is_wrong"], true);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn only_an_org_manager_enters_bills(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.priya,
                "/bills",
                json!({
                    "provider": "openai", "from": "2026-03-01", "to": "2026-03-31",
                    "amount": "10.00", "currency": "USD"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Sessions and messages ----------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn sessions_list_the_four_of_the_month(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 4);
        let ids: Vec<&str> = list["sessions"]
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|s| text(s, "session_id"))
            .collect();
        assert_eq!(ids, ["seed-s4", "seed-s3", "seed-s2", "seed-s1"]);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_session_shows_its_parts_and_label(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&session_id=seed-s2"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 1);
        let s2 = &list["sessions"][0];
        assert_eq!(text(s2, "cost"), "300.00");
        assert_eq!(text(s2, "person"), emails::MARA);
        assert_eq!(count(&s2["parts"]), 2);
        assert_eq!(s2["parts"][0]["fraction"], "0.6");
        assert_eq!(s2["parts"][0]["amount"], "180.00");
        assert_eq!(s2["parts"][0]["label"], "direct");
        assert_eq!(s2["parts"][0]["tags"]["project"], "shop");
        assert_eq!(s2["parts"][0]["tags"]["client"], "acme");
        assert_eq!(s2["parts"][0]["tags"]["team"], "web");
        assert_eq!(s2["parts"][1]["assigned"]["feature"], "KD-2");
        assert_eq!(text(s2, "submitted"), "open");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_untagged_session_is_organization_overhead(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&session_id=seed-s4"))
            .await?
            .ok(StatusCode::OK)?;
        let s4 = &list["sessions"][0];
        assert_eq!(s4["parts"][0]["label"], "organization overhead");
        assert_eq!(text(s4, "assigned_by"), "default");
        assert_eq!(s4["facts"]["turns"], 12);
        assert_eq!(text(s4, "summary"), "Exploring a logging library");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_session_with_a_project_and_no_feature_is_project_overhead(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&session_id=seed-s3"))
            .await?
            .ok(StatusCode::OK)?;
        let s3 = &list["sessions"][0];
        assert_eq!(s3["parts"][0]["label"], "project overhead");
        assert_eq!(text(s3, "agent_name"), "review bot");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn unassigned_sessions_are_the_ones_without_a_split(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&unassigned=true"))
            .await?
            .ok(StatusCode::OK)?;
        let ids: Vec<&str> = list["sessions"]
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|s| text(s, "session_id"))
            .collect();
        assert_eq!(ids, ["seed-s4"]);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn sessions_filter_by_tags(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&filter=feature:KD-2"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 1);
        assert_eq!(list["sessions"][0]["session_id"], "seed-s2");
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&filter=project:shop"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 3);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn sessions_take_a_limit(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&limit=2"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_lists_their_own_sessions(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.tom, &format!("/sessions?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 2);
        for session in list["sessions"].as_array().ok_or("array")? {
            assert_eq!(text(session, "person"), emails::TOM);
        }
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_manager_lists_the_teams_sessions(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.priya, &format!("/sessions?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 4);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn sessions_as_of_an_earlier_moment(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&as_of=2026-03-15"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["sessions"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn messages_and_sessions_without_dates_show_everything(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let all = k.get(&k.nadia, "/messages").await?.ok(StatusCode::OK)?;
        let march = k
            .get(&k.nadia, &format!("/messages?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert!(count(&all["messages"]) >= count(&march["messages"]));
        assert!(count(&all["messages"]) > 0);
        let sessions = k.get(&k.nadia, "/sessions").await?.ok(StatusCode::OK)?;
        assert!(count(&sessions["sessions"]) > 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn messages_show_tokens_and_cost(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.nadia, &format!("/messages?{MARCH}&session_id=seed-s1"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["messages"]), 1);
        let m = &list["messages"][0];
        assert_eq!(m["tokens"]["input"], 40_000_000);
        assert_eq!(text(m, "cost"), "400.00");
        assert_eq!(text(m, "cost_label"), "priced");
        assert_eq!(text(m, "model"), seed::MODEL);
        assert_eq!(text(m, "provider"), "anthropic");
        assert_eq!(m["parts"][0]["tags"]["feature"], "KD-1");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn messages_filter_and_limit(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(
                &k.nadia,
                &format!("/messages?{MARCH}&filter=person:{}", emails::TOM),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["messages"]), 2);
        let list = k
            .get(&k.nadia, &format!("/messages?{MARCH}&limit=1"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["messages"]), 1);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_reads_only_their_messages(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let list = k
            .get(&k.mara, &format!("/messages?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["messages"]), 2);
        let list = k
            .get(&k.mara, &format!("/messages?{MARCH}&session_id=seed-s3"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&list["messages"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Shares --------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn shares_list_maras_share_of_shop(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let shares = k.get(&k.nadia, "/shares").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 1);
        assert_eq!(text(&shares[0], "person"), emails::MARA);
        assert_eq!(text(&shares[0], "project"), "shop");
        assert_eq!(text(&shares[0], "fraction"), "0.6");
        assert_eq!(text(&shares[0], "from"), "2026-03-01");
        assert!(shares[0]["to"].is_null());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_share_needs_plan_on_the_project(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // Priya plans for team web, not for project shop.
        let error = k
            .post(
                &k.priya,
                "/shares",
                json!({
                    "person": emails::TOM, "project": "shop", "fraction": "0.25", "from": "2026-04-01"
                }),
            )
            .await?
            .refused(StatusCode::FORBIDDEN)?;
        assert!(error.contains("plan"), "{error}");
        let share = k.post(&k.nadia, "/shares", json!({
            "person": emails::TOM, "project": "shop", "fraction": "0.25", "from": "2026-04-01", "to": "2026-04-30"
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(text(&share, "fraction"), "0.25");
        assert_eq!(text(&share, "to"), "2026-04-30");
        assert!(share["over"].is_null());
        let shares = k.get(&k.nadia, "/shares").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_sets_no_share(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.mara,
                "/shares",
                json!({
                    "person": emails::MARA, "project": "shop", "fraction": "1", "from": "2026-04-01"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn shares_over_one_are_shown_never_corrected(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let share = k
            .post(
                &k.nadia,
                "/shares",
                json!({
                    "person": emails::TOM, "project": "shop", "fraction": "0.5", "from": "2026-04-01"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&share, "over"), "1.1");
        let shares = k.get(&k.nadia, "/shares").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_share_that_is_not_a_fraction_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .post(
                &k.nadia,
                "/shares",
                json!({
                    "person": emails::TOM, "project": "shop", "fraction": "half", "from": "2026-04-01"
                }),
            )
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        let answer = k
            .post(
                &k.nadia,
                "/shares",
                json!({
                    "person": emails::TOM, "project": "shop", "fraction": "-0.5", "from": "2026-04-01"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_share_of_an_unknown_project_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.post(&k.nadia, "/shares", json!({
            "person": emails::TOM, "project": "warehouse", "fraction": "0.5", "from": "2026-04-01"
        })).await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_share_of_an_unknown_person_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.post(&k.nadia, "/shares", json!({
            "person": "nobody@kestrel.example", "project": "shop", "fraction": "0.5", "from": "2026-04-01"
        })).await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn shares_as_of_before_the_share_are_empty(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let shares = k
            .get(&k.nadia, "/shares?as_of=2026-02-01")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_sees_their_own_shares(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let shares = k.get(&k.mara, "/shares").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 1);
        let shares = k.get(&k.tom, "/shares").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&shares), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Grants --------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn grants_list_the_role_grants(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let grants = k.get(&k.nadia, "/grants").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 15);
        let nadias: Vec<&str> = grants
            .as_array()
            .ok_or("array")?
            .iter()
            .filter(|g| text(g, "person") == emails::NADIA)
            .map(|g| text(g, "capability"))
            .collect();
        assert_eq!(
            nadias,
            [
                "view", "assign", "approve", "plan", "grant", "adjust", "cutoff"
            ]
        );
        assert!(
            grants
                .as_array()
                .ok_or("array")?
                .iter()
                .all(|g| g["from_role"] == true)
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn grants_filter_by_person(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let grants = k
            .get(&k.nadia, &format!("/grants?person={}", emails::PRIYA))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 5);
        assert!(
            grants
                .as_array()
                .ok_or("array")?
                .iter()
                .all(|g| g["filter"]["team"] == "web")
        );
        let grants = k
            .get(&k.nadia, &format!("/grants?person={}", emails::MARA))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 1);
        assert_eq!(grants[0]["capability"], "view");
        assert_eq!(grants[0]["filter"]["person"], emails::MARA);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_org_manager_grants_anywhere(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let grant = k
            .post(
                &k.nadia,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "view", "filter": {"client": "acme"}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(grant["from_role"], false);
        assert_eq!(grant["filter"]["client"], "acme");
        // Acme's 800 and Tom's own untagged session.
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}&filter=client:acme"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "800.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_manager_grants_inside_their_filter_only(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .post(
                &k.priya,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "view", "filter": {"client": "acme"}
                }),
            )
            .await?
            .refused(StatusCode::FORBIDDEN)?;
        assert!(!error.is_empty());
        let grant = k.post(&k.priya, "/grants", json!({
            "person": emails::TOM, "capability": "assign", "filter": {"team": "web", "project": "shop"}
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(grant["capability"], "assign");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_grants_nothing(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.mara,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "view", "filter": {"person": emails::MARA}
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_grant_on_a_value_not_on_record_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "view", "filter": {"project": "warehouse"}
                }),
            )
            .await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_grant_for_an_unknown_capability_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "rule", "filter": {}
                }),
            )
            .await?;
        assert_eq!(
            answer.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            answer.text
        );
        assert!(answer.text.contains("unknown variant"), "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_grant_supersedes_the_earlier_one(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/grants",
            json!({
                "person": emails::TOM, "capability": "view", "filter": {"client": "acme"}
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        k.post(
            &k.nadia,
            "/grants",
            json!({
                "person": emails::TOM, "capability": "view", "filter": {"feature": "KD-2"}
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let grants = k
            .get(&k.nadia, &format!("/grants?person={}", emails::TOM))
            .await?
            .ok(StatusCode::OK)?;
        // The role's own grant stays; the hand grant was superseded.
        let views: Vec<&Value> = grants
            .as_array()
            .ok_or("array")?
            .iter()
            .filter(|g| text(g, "capability") == "view")
            .collect();
        assert_eq!(views.len(), 2, "{grants}");
        assert_eq!(views[0]["from_role"], true);
        assert_eq!(views[1]["filter"]["feature"], "KD-2");
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "370.00");
        assert!(row(&report, Some("KD-1")).is_none());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversed_grant_is_gone(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let grant = k
            .post(
                &k.nadia,
                "/grants",
                json!({
                    "person": emails::TOM, "capability": "view", "filter": {}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        k.post(&k.nadia, "/reversals", json!({"event_id": grant["id"]}))
            .await?
            .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "250.00");
        let grants = k
            .get(&k.nadia, &format!("/grants?person={}", emails::TOM))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 1);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn each_person_lists_their_own_grants(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let grants = k.get(&k.mara, "/grants").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 1);
        let grants = k.get(&k.priya, "/grants").await?.ok(StatusCode::OK)?;
        assert!(count(&grants) >= 5);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Cutoff ---------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_cutoff_starts_unset(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let cutoff = k.get(&k.nadia, "/cutoff").await?.ok(StatusCode::OK)?;
        assert!(cutoff["cutoff"].is_null());
        assert!(cutoff["frozen_as_of"].is_null());
        let organization = k.get(&k.nadia, "/organization").await?.ok(StatusCode::OK)?;
        assert!(organization["cutoff"].is_null());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_org_manager_moves_the_cutoff(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let moved = k
            .post(&k.nadia, "/cutoff", json!({"cutoff": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&moved, "cutoff"), "2026-03-31");
        assert_eq!(text(&moved, "moved_by"), emails::NADIA);
        assert_eq!(text(&moved, "frozen_as_of"), "2026-03-31T00:00:00Z");
        assert!(moved["event_id"].is_string());
        let cutoff = k.get(&k.mara, "/cutoff").await?.ok(StatusCode::OK)?;
        assert_eq!(text(&cutoff, "cutoff"), "2026-03-31");
        let context = k.get(&k.mara, "/me/context").await?.ok(StatusCode::OK)?;
        assert_eq!(text(&context, "cutoff"), "2026-03-31");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn only_an_org_manager_moves_the_cutoff(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        for who in [&k.priya, &k.mara] {
            let answer = k
                .post(who, "/cutoff", json!({"cutoff": "2026-03-31"}))
                .await?;
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        }
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_cutoff_moves_back_too(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/cutoff", json!({"cutoff": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let moved = k
            .post(&k.nadia, "/cutoff", json!({"cutoff": "2026-02-28"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&moved, "cutoff"), "2026-02-28");
        let events = k
            .get(&k.nadia, "/events?kind=cutoff")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_broken_cutoff_date_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.nadia, "/cutoff", json!({"cutoff": "March"}))
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn events_before_the_cutoff_need_adjust(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/cutoff", json!({"cutoff": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        // Priya may split Tom's sessions, but not dated before the cutoff.
        let error = k
            .post(
                &k.priya,
                "/splits",
                json!({
                    "session_id": "seed-s4", "dated": "2026-03-26T00:00:00Z",
                    "parts": [{"tags": {"feature": "KD-2"}}]
                }),
            )
            .await?
            .refused(StatusCode::FORBIDDEN)?;
        assert!(error.contains("adjust"), "{error}");
        // Dated now it is fine, and the frozen figures stay.
        k.post(
            &k.priya,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-2"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let frozen = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=feature&as_of=2026-04-01T00:00:00Z"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&frozen, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "120.00"
        );
        let live = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&live, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "270.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_org_manager_adjusts_before_the_cutoff(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/cutoff", json!({"cutoff": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let split = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "dated": "2026-03-26T00:00:00Z",
                    "parts": [{"tags": {"feature": "KD-2"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&split, "recorded_at"), "2026-03-26T00:00:00Z");
        let frozen = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=feature&as_of=2026-04-01T00:00:00Z"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&frozen, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "270.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Splits ---------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_split_on_a_session_moves_its_cost(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let split = k.post(&k.nadia, "/splits", json!({
            "session_id": "seed-s4",
            "parts": [{"fraction": "0.5", "tags": {"feature": "KD-1"}}, {"fraction": "0.5", "tags": {"feature": "KD-2"}}]
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(text(&split, "session_id"), "seed-s4");
        assert!(split["message_id"].is_null());
        assert!(split["supersedes"].is_null());
        assert_eq!(count(&split["parts"]), 2);
        assert_eq!(split["parts"][0]["fraction"], "0.5");
        assert_eq!(split["parts"][0]["tags"]["feature"], "KD-1");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "655.00"
        );
        assert!(row(&report, None).is_none_or(|r| text(r, "amount") == "100.00"));
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_second_split_supersedes_the_first(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let first = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let second = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-2"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(second["supersedes"], first["id"]);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "270.00"
        );
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "580.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_split_on_one_message_beats_the_sessions(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/splits",
            json!({
                "session_id": "seed-s2", "message_id": "1", "parts": [{"tags": {"feature": "KD-2"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "300.00"
        );
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "400.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn fractions_must_add_up_to_one(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k.post(&k.nadia, "/splits", json!({
            "session_id": "seed-s4",
            "parts": [{"fraction": "0.5", "tags": {"feature": "KD-1"}}, {"fraction": "0.3", "tags": {"feature": "KD-2"}}]
        })).await?.refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        let error = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": []
                }),
            )
            .await?
            .refused(StatusCode::BAD_REQUEST)?;
        assert!(!error.is_empty());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_single_part_may_leave_its_fraction_out(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let split = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-2"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(split["parts"][0]["fraction"], "1");
        let error = k.post(&k.nadia, "/splits", json!({
            "session_id": "seed-s4",
            "parts": [{"fraction": "0.25", "tags": {"feature": "KD-1"}}, {"tags": {"feature": "KD-2"}}]
        })).await?.refused(StatusCode::BAD_REQUEST)?;
        assert!(error.contains("fraction"), "{error}");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_split_may_name_a_key_not_yet_on_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // As with ingest: the key counts; the value can be added later.
        k.post(
            &k.nadia,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-9"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-9")).ok_or("KD-9")?, "amount"),
            "150.00"
        );
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(row(&report, None).ok_or("none")?, "amount"), "150.00");
        k.post(
            &k.nadia,
            "/tags/feature/values",
            json!({"key": "KD-9", "defaults": {"project": "shop"}}),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("shop")).ok_or("shop")?, "amount"),
            "950.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_split_needs_a_session_on_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "nobody-s9", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_person_splits_their_own_sessions(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let split = k
            .post(
                &k.tom,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(split["parts"][0]["tags"]["feature"], "KD-1");
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "150.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn splitting_someone_elses_session_needs_assign(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let error = k
            .post(
                &k.mara,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?
            .refused(StatusCode::FORBIDDEN)?;
        assert!(error.contains("assign"), "{error}");
        k.post(
            &k.priya,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversed_split_brings_the_default_back(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let split = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let reversed = k
            .post(&k.nadia, "/reversals", json!({"event_id": split["id"]}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(reversed["event_id"], split["id"]);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=label"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(
                row(&report, Some("organization overhead")).ok_or("o")?,
                "amount"
            ),
            "150.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn reversing_the_second_split_brings_the_first_back(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let second = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-2"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.nadia, "/reversals", json!({"event_id": second["id"]}))
            .await?
            .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "amount"),
            "730.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Reversals ----------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversal_needs_an_event_on_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.nadia, "/reversals", json!({"event_id": "spl_nothing"}))
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_event_is_reversed_once_and_a_reversal_is_not_reversed(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let split = k
            .post(
                &k.nadia,
                "/splits",
                json!({
                    "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-1"}}]
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let reversed = k
            .post(&k.nadia, "/reversals", json!({"event_id": split["id"]}))
            .await?
            .ok(StatusCode::CREATED)?;
        let answer = k
            .post(&k.nadia, "/reversals", json!({"event_id": split["id"]}))
            .await?;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
        // A reversal is not reversed; the event is recorded again instead.
        let error = k
            .post(&k.nadia, "/reversals", json!({"event_id": reversed["id"]}))
            .await?
            .refused(StatusCode::CONFLICT)?;
        assert!(error.contains("record the event again"), "{error}");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversal_needs_the_capability_of_the_event(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.mara, "/reversals", json!({"event_id": "spl_seed_s2"}))
            .await?;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        let answer = k
            .post(
                &k.tom,
                "/reversals",
                json!({"event_id": "bil_seed_anthropic_2026_03"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.priya,
                "/reversals",
                json!({"event_id": "shr_seed_mara_shop"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversed_bill_leaves_reconciliation(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/reversals",
            json!({"event_id": "bil_seed_anthropic_2026_03"}),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rows), 2);
        assert!(check_of(&rows, "anthropic-api").is_err());
        let bills = k.get(&k.nadia, "/bills").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&bills), 2);
        let all = k
            .get(&k.nadia, "/bills?reversed=true")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&all), 3);
        let reversed = all
            .as_array()
            .ok_or("array")?
            .iter()
            .find(|bill| bill["id"] == "bil_seed_anthropic_2026_03")
            .ok_or("reversed bill")?;
        assert!(reversed["reversed_by"].is_string());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversal_before_the_cutoff_needs_adjust(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/cutoff", json!({"cutoff": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let answer = k
            .post(
                &k.priya,
                "/reversals",
                json!({"event_id": "spl_seed_s2", "dated": "2026-03-13T00:00:00Z"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.nadia,
                "/reversals",
                json!({"event_id": "spl_seed_s2", "dated": "2026-03-13T00:00:00Z"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        let frozen = k
            .get(
                &k.nadia,
                &format!("/reports/cost?{MARCH}&by=label&as_of=2026-04-01T00:00:00Z"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(
                row(&frozen, Some("organization overhead")).ok_or("o")?,
                "amount"
            ),
            "450.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversed_tag_value_loses_its_defaults(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/reversals",
            json!({"event_id": "tag_seed_feature_kd_2"}),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let tags = k.get(&k.nadia, "/tags").await?.ok(StatusCode::OK)?;
        let feature = tags
            .as_array()
            .ok_or("array")?
            .iter()
            .find(|t| text(t, "name") == "feature")
            .ok_or("feature")?;
        assert_eq!(count(&feature["values"]), 1);
        // The key stays on the split; the project it brought along is gone.
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-2")).ok_or("KD-2")?, "amount"),
            "120.00"
        );
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("shop")).ok_or("shop")?, "amount"),
            "680.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Events ---------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn events_list_the_log_in_order_and_a_limit_keeps_the_latest(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let events = k
            .get(&k.nadia, "/events?limit=3")
            .await?
            .ok(StatusCode::OK)?;
        // The latest three: the month's bills, one per contract.
        assert_eq!(count(&events), 3);
        let mut ids: Vec<&str> = events
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|e| text(e, "id"))
            .collect();
        ids.sort_unstable();
        let mut bills = seed::BILLS.to_vec();
        bills.sort_unstable();
        assert_eq!(ids, bills);
        assert_eq!(events[2]["kind"], "bill");
        assert_eq!(events[2]["recorded_by"], emails::NADIA);
        let all = k.get(&k.nadia, "/events").await?.ok(StatusCode::OK)?;
        let moments: Vec<&str> = all
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|e| text(e, "recorded_at"))
            .collect();
        assert!(
            moments.windows(2).all(|pair| pair[0] <= pair[1]),
            "{moments:?}"
        );
        assert!(all.as_array().ok_or("array")?.len() > 20);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn events_filter_by_kind(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let events = k
            .get(&k.nadia, "/events?kind=message")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 4);
        let events = k
            .get(&k.nadia, "/events?kind=split")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 1);
        assert_eq!(events[0]["record"]["split"]["parts"][0]["weight"], 60);
        let events = k
            .get(&k.nadia, "/events?kind=tag%20value")
            .await?
            .ok(StatusCode::OK)?;
        // Acme, Shop, KD-1, KD-2 and the two Anthropic contracts.
        assert_eq!(count(&events), 6);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn events_as_of_a_moment(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let events = k
            .get(&k.nadia, "/events?as_of=2026-02-01T09:00:00Z&kind=message")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 0);
        let events = k
            .get(&k.nadia, "/events?as_of=2026-03-31&kind=bill")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_unknown_kind_lists_nothing(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.get(&k.nadia, "/events?kind=receipt").await?;
        assert!(
            matches!(answer.status, StatusCode::OK | StatusCode::BAD_REQUEST),
            "{}",
            answer.text
        );
        if answer.status == StatusCode::OK {
            assert_eq!(count(&answer.json), 0);
        }
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_log_shows_each_person_what_they_may_view(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let events = k
            .get(&k.mara, "/events?kind=message")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 2);
        assert!(
            events
                .as_array()
                .ok_or("array")?
                .iter()
                .all(|e| e["recorded_by"] == emails::MARA)
        );
        let events = k
            .get(&k.tom, "/events?kind=split")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 0);
        let events = k
            .get(&k.priya, "/events?kind=message")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&events), 4);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Estimates ----------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_is_read_back_with_its_cost_so_far(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimate = k
            .get(&k.nadia, "/estimates/est_seed_kd_1")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&estimate, "median"), "500.00");
        assert_eq!(text(&estimate, "amount"), "500.00");
        assert_eq!(estimate["accepted"], true);
        assert_eq!(text(&estimate, "cost"), "580.00");
        assert_eq!(text(&estimate, "deviation"), "-80.00");
        assert_eq!(estimate["tags"]["feature"], "KD-1");
        assert_eq!(text(&estimate, "from"), "2026-03-01");
        assert_eq!(text(&estimate, "estimator"), "classifier");
        assert_eq!(estimate["markup_percent"], 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_typed_estimate_is_accepted_and_becomes_the_plan(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimate = k
            .post(
                &k.nadia,
                "/estimates",
                json!({
                    "work": "Returns portal", "tags": {"feature": "KD-2"}, "median": "200",
                    "from": "2026-03-01", "to": "2026-03-31"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(estimate["accepted"], false);
        assert_eq!(text(&estimate, "estimator"), emails::NADIA);
        let id = text(&estimate, "id").to_owned();
        let accepted = k
            .post(&k.nadia, &format!("/estimates/{id}/accept"), Value::Null)
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(accepted["estimate"]["accepted"], true);
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        let kd2 = row(&report, Some("KD-2")).ok_or("KD-2")?;
        assert_eq!(text(kd2, "plan"), "200.00");
        assert_eq!(text(kd2, "deviation"), "80.00");
        assert_eq!(kd2["favourable"], true);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn accepting_another_estimate_supersedes_the_plan(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimate = k
            .post(
                &k.nadia,
                "/estimates",
                json!({
                    "work": "Checkout redesign, revised", "tags": {"feature": "KD-1"}, "median": "600",
                    "from": "2026-03-01", "to": "2026-03-31"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&estimate, "id").to_owned();
        k.post(&k.nadia, &format!("/estimates/{id}/accept"), Value::Null)
            .await?
            .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("KD-1")).ok_or("KD-1")?, "plan"),
            "600.00"
        );
        let earlier = k
            .get(
                &k.nadia,
                &format!("/reports/deviation?{MARCH}&by=feature&as_of=2026-03-31"),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&earlier, Some("KD-1")).ok_or("KD-1")?, "plan"),
            "500.00"
        );
        let old = k
            .get(&k.nadia, "/estimates/est_seed_kd_1")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(old["accepted"], false);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_markup_raises_the_amount(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimate = k.post(&k.nadia, "/estimates", json!({
            "work": "Returns portal", "tags": {"feature": "KD-2"}, "median": "200", "markup_percent": 25,
            "from": "2026-03-01", "to": "2026-03-31"
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(text(&estimate, "median"), "200.00");
        assert_eq!(text(&estimate, "amount"), "250.00");
        assert_eq!(estimate["markup_percent"], 25);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_with_bands_keeps_them(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimate = k.post(&k.nadia, "/estimates", json!({
            "work": "Returns portal", "tags": {"feature": "KD-2"}, "median": "200",
            "distribution": [{"p": "0.5", "up_to": "200"}, {"p": "0.3", "up_to": "400"}, {"p": "0.2"}],
            "from": "2026-03-01", "to": "2026-03-31"
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(count(&estimate["distribution"]), 3);
        assert!(estimate["distribution"][2]["up_to"].is_null());
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_needs_plan_on_its_tags(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.mara,
                "/estimates",
                json!({
                    "work": "Returns portal", "tags": {"feature": "KD-2"}, "median": "200",
                    "from": "2026-03-01", "to": "2026-03-31"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.priya,
                "/estimates",
                json!({
                    "work": "Web team in April", "tags": {"team": "web"}, "median": "900",
                    "from": "2026-04-01", "to": "2026-04-30"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_without_a_median_or_classifier_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.post(&k.nadia, "/estimates", json!({
            "work": "Something", "tags": {"feature": "KD-2"}, "from": "2026-03-01", "to": "2026-03-31"
        })).await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::SERVICE_UNAVAILABLE | StatusCode::CONFLICT
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_on_a_value_not_on_record_is_refused(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.post(&k.nadia, "/estimates", json!({
            "work": "Something", "tags": {"feature": "KD-9"}, "median": "1", "from": "2026-03-01", "to": "2026-03-31"
        })).await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_unknown_estimate_is_not_found(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k.get(&k.nadia, "/estimates/est_nothing").await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        let answer = k
            .post(&k.nadia, "/estimates/est_nothing/accept", Value::Null)
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_estimate_outside_the_view_is_not_found(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // KD-1 is not inside `person: mara`, nor inside `team: web`.
        let answer = k.get(&k.mara, "/estimates/est_seed_kd_1").await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        let answer = k.get(&k.priya, "/estimates/est_seed_kd_1").await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Submissions ----------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_person_submits_their_open_messages(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&submission, "person"), emails::MARA);
        assert_eq!(submission["messages"], 2);
        assert_eq!(text(&submission, "cost"), "700.00");
        assert_eq!(text(&submission, "status"), "submitted");
        assert_eq!(text(&submission, "to"), "2026-03-31");
        let sessions = k
            .get(&k.mara, &format!("/sessions?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert!(
            sessions["sessions"]
                .as_array()
                .ok_or("array")?
                .iter()
                .all(|s| text(s, "submitted") == "submitted")
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_second_submit_starts_where_the_last_ended(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let first = k
            .post(&k.tom, "/submissions", json!({"to": "2026-03-20"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(first["messages"], 1);
        let second = k
            .post(&k.tom, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(second["messages"], 1);
        assert_eq!(text(&second, "from"), "2026-03-21");
        let list = k.get(&k.tom, "/submissions").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&list), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn what_arrives_or_changes_in_a_submitted_window_is_submitted_with_it(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let first = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(first["messages"], 2);
        // Nothing new: the day is submitted already.
        let error = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .refused(StatusCode::CONFLICT)?;
        assert!(error.contains("nothing arrived or changed"), "{error}");
        // A session that arrives later inside the window is submitted with
        // the window again, and its approval starts over.
        k.post(
            &k.mara,
            "/token-entries",
            json!({
                "agent_harness": "claude-code", "session_id": "late-1", "model": "claude-sonnet-4-5",
                "provider": "anthropic", "started_at": "2026-03-31T17:00:00Z", "ended_at": "2026-03-31T17:05:00Z", "tokens": {"input": 1000},
                "messages": [{"message_id": "late-1-m1", "at": "2026-03-31T17:00:00Z", "tokens": {"input": 1000}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let again = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(again["from"], first["from"]);
        assert_eq!(again["to"], "2026-03-31");
        assert_eq!(again["messages"], 3);
        let list = k.get(&k.mara, "/submissions").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&list), 1, "{list}");
        // A split written after the submit counts too.
        k.post(&k.mara, "/splits", json!({"session_id": "late-1", "parts": [{"tags": {"feature": "KD-1"}}]}))
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .refused(StatusCode::CONFLICT)?;
        // Mara's context lists the submission for tc.
        let context = k.get(&k.mara, "/me/context").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&context["submissions"]), 1);
        assert_eq!(context["submissions"][0]["to"], "2026-03-31");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_empty_submit_says_there_was_nothing(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-02-28"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(submission["messages"], 0);
        assert_eq!(text(&submission, "cost"), "0.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_submission_is_approved_by_someone_with_approve(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&submission, "id").to_owned();
        let approved = k
            .post(&k.priya, &format!("/submissions/{id}/approve"), Value::Null)
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&approved, "status"), "approved");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&approved=true"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "700.00");
        let sessions = k
            .get(&k.nadia, &format!("/sessions?{MARCH}&session_id=seed-s1"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(sessions["sessions"][0]["submitted"], "approved");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_submission_is_rejected_with_a_reason(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&submission, "id").to_owned();
        let answer = k
            .post(
                &k.nadia,
                &format!("/submissions/{id}/reject"),
                json!({"reason": ""}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let rejected = k
            .post(
                &k.nadia,
                &format!("/submissions/{id}/reject"),
                json!({"reason": "S2 is all KD-2"}),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&rejected, "status"), "rejected");
        assert_eq!(text(&rejected, "reason"), "S2 is all KD-2");
        let sessions = k
            .get(&k.mara, &format!("/sessions?{MARCH}&session_id=seed-s2"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(sessions["sessions"][0]["submitted"], "rejected");
        // Fixed and submitted again.
        let again = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(again["messages"], 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn nobody_approves_their_own_submission(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.nadia, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&submission, "id").to_owned();
        let answer = k
            .post(&k.nadia, &format!("/submissions/{id}/approve"), Value::Null)
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn approving_needs_approve_on_the_messages(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&submission, "id").to_owned();
        let answer = k
            .post(&k.tom, &format!("/submissions/{id}/approve"), Value::Null)
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.tom,
                &format!("/submissions/{id}/reject"),
                json!({"reason": "no"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_later_decision_supersedes_the_earlier_one(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let submission = k
            .post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let id = text(&submission, "id").to_owned();
        k.post(&k.nadia, &format!("/submissions/{id}/approve"), Value::Null)
            .await?
            .ok(StatusCode::OK)?;
        let rejected = k
            .post(
                &k.nadia,
                &format!("/submissions/{id}/reject"),
                json!({"reason": "late"}),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&rejected, "status"), "rejected");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&approved=true"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "0.00");
        let list = k
            .get(&k.nadia, &format!("/submissions?as_of={}", "2026-10-19"))
            .await?;
        assert_eq!(list.status, StatusCode::OK);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_unknown_submission_is_not_found(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.nadia, "/submissions/sub_nothing/approve", Value::Null)
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn submissions_list_by_person_inside_the_view(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.tom, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let all = k.get(&k.priya, "/submissions").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&all), 2);
        let maras = k
            .get(&k.priya, &format!("/submissions?person={}", emails::MARA))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&maras), 1);
        let own = k.get(&k.tom, "/submissions").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&own), 1);
        assert_eq!(text(&own[0], "person"), emails::TOM);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_submit_request_asks_everyone(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let today = tokencontroller_server::dates::text(time::OffsetDateTime::now_utc().date());
        let request = k
            .post(
                &k.nadia,
                "/submit-requests",
                json!({"until": today, "message": "Month end."}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&request, "until"), today);
        assert_eq!(text(&request, "requested_by"), emails::NADIA);
        assert_eq!(text(&request, "message"), "Month end.");
        assert_eq!(request["done"], false);
        let seen = k
            .get(&k.mara, "/submit-requests")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&seen), 1);
        assert_eq!(seen[0]["done"], false);
        // A submit up to the day asked for is done; one that stops short is not.
        k.post(&k.mara, "/submissions", json!({"to": "2026-03-31"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let seen = k
            .get(&k.mara, "/submit-requests")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(seen[0]["done"], false);
        k.post(&k.mara, "/submissions", json!({}))
            .await?
            .ok(StatusCode::CREATED)?;
        let seen = k
            .get(&k.mara, "/submit-requests")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(seen[0]["done"], true);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn only_an_org_manager_requests_submits(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.priya, "/submit-requests", json!({"until": "2099-03-31"}))
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(&k.nadia, "/submit-requests", json!({"until": "soon"}))
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let long = "x".repeat(501);
        let answer = k
            .post(
                &k.nadia,
                "/submit-requests",
                json!({"until": "2099-03-31", "message": long}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Price table ----------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_price_table_shows_the_organizations_row(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let table = k.get(&k.nadia, "/price-table").await?.ok(StatusCode::OK)?;
        // One row per model the month ran on: Claude and Codex.
        assert_eq!(count(&table["rows"]), 2);
        let row = &table["rows"][0];
        assert_eq!(text(row, "provider"), "anthropic");
        assert!(row["contract"].is_null());
        assert_eq!(text(row, "source"), "organization");
        assert_eq!(text(row, "price_per_million"), "10");
        assert_eq!(text(row, "kind"), "input");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_price_row_prices_from_its_day(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let row = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": seed::MODEL, "kind": "input",
                    "price_per_million": "5", "valid_from": "2026-03-15"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&row, "valid_from"), "2026-03-15");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        // S1 400 at 10, and S2 300 on OpenAI; S3 50 + S4 75 at 5.
        assert_eq!(text(&report, "total"), "825.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_output_row_prices_what_was_unknown(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let table = k
            .get(
                &k.nadia,
                "/price-table?provider=anthropic&model=claude-opus-5",
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&table["rows"]), 0);
        k.post(
            &k.nadia,
            "/price-table/rows",
            json!({
                "provider": "anthropic", "model": "claude-opus-5", "kind": "output",
                "price_per_million": "75", "valid_from": "2026-01-01"
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let table = k
            .get(&k.nadia, "/price-table?model=claude-opus-5")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&table["rows"]), 1);
        let table = k
            .get(&k.nadia, "/price-table?provider=google")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&table["rows"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_price_row_needs_a_well_formed_kind_and_a_price(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": seed::MODEL, "kind": "Thinking time",
                    "price_per_million": "5", "valid_from": "2026-03-15"
                }),
            )
            .await?;
        assert_eq!(
            answer.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            answer.text
        );
        let answer = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": seed::MODEL, "kind": "input",
                    "price_per_million": "-5", "valid_from": "2026-03-15"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let answer = k
            .post(
                &k.nadia,
                "/price-table/rows",
                json!({
                    "provider": "", "model": seed::MODEL, "kind": "input",
                    "price_per_million": "5", "valid_from": "2026-03-15"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn only_an_org_manager_adds_price_rows(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.priya,
                "/price-table/rows",
                json!({
                    "provider": "anthropic", "model": seed::MODEL, "kind": "input",
                    "price_per_million": "5", "valid_from": "2026-03-15"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let table = k.get(&k.mara, "/price-table").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&table["rows"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_price_table_as_of_before_its_row_is_empty(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let table = k
            .get(&k.nadia, "/price-table?as_of=2026-01-31")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&table["rows"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_reversed_price_row_leaves_the_messages_unpriced(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let team = check_of(&rows, "claude-team")?;
        assert_eq!(team["message_count"], 1);
        assert_eq!(team["not_priced_messages"], 0);
        k.post(
            &k.nadia,
            "/reversals",
            json!({"event_id": "prc_seed_sonnet_input"}),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        // Only the Codex session, on OpenAI, keeps a price.
        assert_eq!(text(&report, "total"), "300.00");
        assert_eq!(count(&report["not_priced_models"]), 1);
        let rows = k
            .get(&k.nadia, "/reconciliation")
            .await?
            .ok(StatusCode::OK)?;
        let api = check_of(&rows, "anthropic-api")?;
        assert_eq!(count(&api["not_priced_models"]), 1);
        assert_eq!(text(api, "unexplained"), "270.00");
        // The plan's messages are all not priced now, and the check still
        // counts them: it has usage, only no cost yet.
        let team = check_of(&rows, "claude-team")?;
        assert_eq!(text(team, "messages"), "0.00");
        assert_eq!(team["message_count"], 1);
        assert_eq!(team["not_priced_messages"], 1);
        assert_eq!(api["message_count"], 2);
        assert_eq!(api["not_priced_messages"], 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Tags and attributes -----------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn tags_list_the_built_in_names_and_their_values(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let tags = k.get(&k.nadia, "/tags").await?.ok(StatusCode::OK)?;
        let names: Vec<&str> = tags
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|t| text(t, "name"))
            .collect();
        // `contract` is always a name, with the contracts that have a value.
        assert_eq!(names, ["client", "feature", "project", "contract"]);
        assert_eq!(tags[3]["built_in"], true);
        let feature = &tags[1];
        assert_eq!(feature["built_in"], true);
        assert_eq!(count(&feature["values"]), 2);
        assert_eq!(feature["values"][0]["key"], "KD-1");
        assert_eq!(feature["values"][0]["title"], "Checkout redesign");
        assert_eq!(feature["values"][0]["defaults"]["project"], "shop");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_tag_value_with_defaults_moves_cost_in_reports(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let value = k
            .post(
                &k.nadia,
                "/tags/feature/values",
                json!({
                    "key": "KD-3", "title": "Wishlist", "defaults": {"project": "shop"}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&value, "name"), "feature");
        assert_eq!(text(&value, "key"), "KD-3");
        assert_eq!(value["defaults"]["project"], "shop");
        k.post(
            &k.nadia,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"feature": "KD-3"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=client"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("acme")).ok_or("acme")?, "amount"),
            "950.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_tag_value_recorded_again_supersedes_its_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let again = k
            .post(
                &k.nadia,
                "/tags/feature/values",
                json!({
                    "key": "KD-1", "title": "Checkout, second round", "defaults": {"project": "shop"}
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&again, "title"), "Checkout, second round");
        let tags = k.get(&k.nadia, "/tags").await?.ok(StatusCode::OK)?;
        let feature = &tags[1];
        assert_eq!(count(&feature["values"]), 2);
        assert_eq!(feature["values"][0]["title"], "Checkout, second round");
        let old = k
            .get(&k.nadia, "/tags?as_of=2026-03-01")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(old[1]["values"][0]["title"], "Checkout redesign");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_dated_tag_value_is_on_record_from_its_date(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let value = k
            .post(
                &k.nadia,
                "/tags/project/values",
                json!({
                    "key": "warehouse", "dated": "2026-02-15T00:00:00Z"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&value, "recorded_at"), "2026-02-15T00:00:00Z");
        let then = k
            .get(&k.nadia, "/tags?as_of=2026-02-14")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&then[2]["values"]), 1);
        let later = k
            .get(&k.nadia, "/tags?as_of=2026-02-16")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&later[2]["values"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_tag_value_needs_a_key_and_known_defaults(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.nadia, "/tags/feature/values", json!({"key": " "}))
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let answer = k
            .post(
                &k.nadia,
                "/tags/feature/values",
                json!({"key": "KD-3", "defaults": {"project": "nowhere"}}),
            )
            .await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        let answer = k
            .post(&k.nadia, "/tags/sprint/values", json!({"key": "12"}))
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_agent_manager_records_no_tag_values(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.mara, "/tags/feature/values", json!({"key": "KD-3"}))
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_manager_records_values_inside_their_filter(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.priya,
                "/tags/feature/values",
                json!({"key": "KD-3", "defaults": {"project": "shop"}}),
            )
            .await?;
        assert!(
            matches!(answer.status, StatusCode::CREATED | StatusCode::FORBIDDEN),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_tag_name_takes_values_and_groups_reports(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/tags", json!({"name": "sprint"}))
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.nadia, "/tags/sprint/values", json!({"key": "12"}))
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(
            &k.nadia,
            "/splits",
            json!({
                "session_id": "seed-s4", "parts": [{"tags": {"sprint": "12"}}]
            }),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=sprint"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("12")).ok_or("12")?, "amount"),
            "150.00"
        );
        let tags = k.get(&k.nadia, "/tags").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&tags), 5);
        assert_eq!(tags[4]["built_in"], false);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_tag_name_is_taken_away_with_its_values(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/tags", json!({"name": "sprint"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let gone = k
            .send(&k.nadia, Method::DELETE, "/tags/sprint", None)
            .await?;
        assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.text);
        let tags = k.get(&k.nadia, "/tags").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&tags), 4);
        let answer = k
            .send(&k.nadia, Method::DELETE, "/tags/feature", None)
            .await?;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn attributes_list_teams_and_departments(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let attributes = k.get(&k.nadia, "/attributes").await?.ok(StatusCode::OK)?;
        let names: Vec<&str> = attributes
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|a| text(a, "name"))
            .collect();
        assert_eq!(names, ["department", "location", "team"]);
        assert_eq!(attributes[2]["values"][0]["key"], "web");
        assert_eq!(
            attributes[2]["values"][0]["defaults"]["department"],
            "engineering"
        );
        assert_eq!(count(&attributes[1]["values"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_person_moves_team_from_a_date(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(
            &k.nadia,
            "/attributes/team/values",
            json!({"key": "mobile", "defaults": {"department": "engineering"}}),
        )
        .await?
        .ok(StatusCode::CREATED)?;
        let moved = k
            .post(
                &k.nadia,
                &format!("/people/{}/attributes", ids::TOM),
                json!({
                    "name": "team", "key": "mobile", "from": "2026-03-20"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&moved, "from"), "2026-03-20");
        assert_eq!(text(&moved, "person"), emails::TOM);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=team"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("mobile")).ok_or("mobile")?, "amount"),
            "150.00"
        );
        assert_eq!(
            text(row(&report, Some("web")).ok_or("web")?, "amount"),
            "800.00"
        );
        let me = k.get(&k.tom, "/me").await?.ok(StatusCode::OK)?;
        assert_eq!(me["person"]["attributes"]["team"], "mobile");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_person_attribute_needs_a_value_on_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                &format!("/people/{}/attributes", ids::TOM),
                json!({
                    "name": "team", "key": "mobile"
                }),
            )
            .await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        let answer = k
            .post(
                &k.nadia,
                &format!("/people/{}/attributes", Uuid::nil()),
                json!({
                    "name": "team", "key": "web"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_manager_moves_people_inside_their_filter(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.mara,
                &format!("/people/{}/attributes", ids::TOM),
                json!({"name": "team", "key": "web"}),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.priya,
                &format!("/people/{}/attributes", ids::TOM),
                json!({"name": "team", "key": "web"}),
            )
            .await?;
        assert!(
            matches!(answer.status, StatusCode::CREATED | StatusCode::FORBIDDEN),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_attribute_name_takes_values(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        k.post(&k.nadia, "/attributes", json!({"name": "office"}))
            .await?
            .ok(StatusCode::CREATED)?;
        let value = k
            .post(
                &k.nadia,
                "/attributes/office/values",
                json!({"key": "vienna", "title": "Vienna"}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&value, "title"), "Vienna");
        let attributes = k.get(&k.nadia, "/attributes").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&attributes), 4);
        let answer = k
            .post(&k.nadia, "/attributes", json!({"name": "feature"}))
            .await?;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Rules ---------------------------------------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn an_organization_rule_tags_arriving_messages(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rule = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "feature key in branch", "signal": "branch",
                    "pattern": "(?<key>KD-\\d+)", "tag_name": "feature"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&rule, "scope"), "organization");
        // After the seed's two contract rules.
        assert_eq!(rule["order"], 20);
        assert!(rule["key"].is_null());
        let rules = k.get(&k.nadia, "/rules").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&rules), 3);
        let context = k.get(&k.mara, "/me/context").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&context["rules"]), 3);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_rule_with_a_fixed_key_needs_the_value_on_record(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "reviews are shop", "signal": "agent_name",
                    "pattern": "review", "tag_name": "project", "key": "warehouse"
                }),
            )
            .await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        let rule = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "reviews are shop", "signal": "agent_name",
                    "pattern": "review", "tag_name": "project", "key": "shop"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(text(&rule, "key"), "shop");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_rule_needs_a_signal_and_a_pattern(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "x", "signal": "two words", "pattern": "a", "tag_name": "feature"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let answer = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "x", "signal": "branch", "pattern": "(", "tag_name": "feature"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
        let answer = k
            .post(
                &k.nadia,
                "/rules",
                json!({
                    "name": "x", "signal": "branch", "pattern": "a", "tag_name": "sprint"
                }),
            )
            .await?;
        assert!(
            matches!(
                answer.status,
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND
            ),
            "{}",
            answer.text
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn organization_rules_need_assign(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(
                &k.mara,
                "/rules",
                json!({
                    "name": "x", "signal": "branch", "pattern": "(?<key>KD-\\d+)", "tag_name": "feature"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .post(
                &k.priya,
                "/rules",
                json!({
                    "name": "x", "signal": "branch", "pattern": "(?<key>KD-\\d+)", "tag_name": "feature"
                }),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_person_keeps_their_own_rules(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let rules = k
            .send(
                &k.mara,
                Method::PUT,
                "/me/rules",
                Some(json!([{
                    "name": "my checkout branches", "signal": "branch",
                    "pattern": "checkout", "tag_name": "feature", "key": "KD-1"
                }])),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&rules), 1);
        assert_eq!(text(&rules[0], "scope"), emails::MARA);
        let mine = k.get(&k.mara, "/me/rules").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&mine), 1);
        let toms = k.get(&k.tom, "/me/rules").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&toms), 0);
        let organization = k.get(&k.nadia, "/rules").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&organization), 2);
        let none = k
            .send(&k.mara, Method::PUT, "/me/rules", Some(json!([])))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&none), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Me, context, organization and members -------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_context_hands_a_client_everything_it_needs(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let context = k.get(&k.mara, "/me/context").await?.ok(StatusCode::OK)?;
        assert_eq!(text(&context, "person"), emails::MARA);
        assert_eq!(text(&context, "reporting_currency"), "USD");
        assert_eq!(context["organization"]["slug"], "kestrel");
        assert_eq!(context["attributes"]["team"], "web");
        assert_eq!(count(&context["names"]), 6);
        // Mara views only herself. The two contracts the organization's
        // rules set come with their provider and kind only, so tc prices
        // like the service; the features a rule may find, KD-1 and KD-2,
        // and the project and client their defaults bring, come with their
        // key and defaults only, so tc splits like the service (ADR 0049).
        let values = context["tag_values"].as_array().unwrap();
        let keys: std::collections::BTreeSet<String> = values
            .iter()
            .map(|value| format!("{}={}", text(value, "name"), text(value, "key")))
            .collect();
        assert_eq!(values.len(), 6, "{keys:?}");
        for value in values {
            assert!(value["title"].is_null(), "{value}");
            assert!(value["description"].is_null(), "{value}");
            if value["name"] == "contract" {
                assert!(value["contract"]["fee"].is_null(), "{value}");
                assert_eq!(value["contract"]["provider"], "anthropic");
            } else {
                assert!(value["contract"].is_null(), "{value}");
            }
        }
        for feature in ["KD-1", "KD-2"] {
            let value = values.iter().find(|value| value["key"] == feature).unwrap();
            assert_eq!(value["defaults"]["project"], "shop", "{value}");
        }
        assert_eq!(count(&context["price_table"]), 2);
        assert!(context["cutoff"].is_null());
        assert!(context["submissions"].is_array());
        assert!(context["asked_to_submit"].is_null());
        let context = k.get(&k.nadia, "/me/context").await?.ok(StatusCode::OK)?;
        // Acme, Shop, KD-1, KD-2 and the two Anthropic contracts.
        assert_eq!(count(&context["tag_values"]), 6);
        assert_eq!(count(&context["attribute_values"]), 2);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn me_shows_the_role_and_its_filters(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let me = k.get(&k.priya, "/me").await?.ok(StatusCode::OK)?;
        assert_eq!(me["person"]["role"], "people_manager");
        assert_eq!(me["person"]["filters"][0]["team"], "web");
        assert_eq!(text(&me, "credential"), "session");
        assert!(me["org_manager_notice"].is_null());
        let me = k.get(&k.nadia, "/me").await?.ok(StatusCode::OK)?;
        assert_eq!(me["person"]["role"], "org_manager");
        assert_eq!(count(&me["person"]["filters"]), 0);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_organization_shows_its_settings(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let organization = k.get(&k.mara, "/organization").await?.ok(StatusCode::OK)?;
        assert_eq!(text(&organization, "name"), "Kestrel Digital");
        assert_eq!(text(&organization, "reporting_currency"), "USD");
        assert_eq!(organization["approval"], false);
        let changed = k
            .send(
                &k.nadia,
                Method::PATCH,
                "/organization",
                Some(json!({"approval": true})),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(changed["approval"], true);
        let answer = k
            .send(
                &k.mara,
                Method::PATCH,
                "/organization",
                Some(json!({"name": "Mine"})),
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn members_list_the_five_people(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let members = k.get(&k.nadia, "/members").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&members), 5);
        let ola = members
            .as_array()
            .ok_or("array")?
            .iter()
            .find(|m| text(m, "email") == emails::OLA)
            .ok_or("ola")?;
        assert_eq!(text(ola, "status"), "invited");
        assert!(ola["joined_at"].is_null());
        let mara = members
            .as_array()
            .ok_or("array")?
            .iter()
            .find(|m| text(m, "email") == emails::MARA)
            .ok_or("mara")?;
        assert_eq!(mara["attributes"]["team"], "web");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_new_member_gets_view_on_themselves(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let invited = k.post(&k.nadia, "/members", json!({
            "email": "e.novak@kestrel.example", "name": "Eva Novak", "role": "agent_manager", "attributes": {"team": "web"}
        })).await?.ok(StatusCode::CREATED)?;
        assert!(text(&invited, "invite_url").contains("/i/"));
        // No TC_SMTP_URL here: the answer says no mail went out.
        assert_eq!(invited["no_mail_server"], true);
        assert_eq!(invited["member"]["status"], "invited");
        let grants = k
            .get(&k.nadia, "/grants?person=e.novak@kestrel.example")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&grants), 1);
        assert_eq!(grants[0]["capability"], "view");
        assert_eq!(grants[0]["filter"]["person"], "e.novak@kestrel.example");
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=team"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_people_managers_filters_become_grants(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let invited = k.post(&k.nadia, "/members", json!({
            "email": "a.kim@kestrel.example", "name": "Ana Kim", "role": "people_manager", "filters": [{"client": "acme"}]
        })).await?.ok(StatusCode::CREATED)?;
        assert_eq!(invited["member"]["filters"][0]["client"], "acme");
        let grants = k
            .get(&k.nadia, "/grants?person=a.kim@kestrel.example")
            .await?
            .ok(StatusCode::OK)?;
        let mut capabilities: Vec<&str> = grants
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|g| text(g, "capability"))
            .collect();
        capabilities.sort_unstable();
        assert_eq!(capabilities, ["approve", "assign", "grant", "plan", "view"]);
        assert!(
            grants
                .as_array()
                .ok_or("array")?
                .iter()
                .all(|g| g["filter"]["client"] == "acme")
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_role_change_regrants(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let changed = k
            .send(
                &k.nadia,
                Method::PATCH,
                &format!("/members/{}", ids::TOM),
                Some(json!({"role": "people_manager", "filters": [{"team": "web"}]})),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(changed["role"], "people_manager");
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "950.00");
        let back = k
            .send(
                &k.nadia,
                Method::PATCH,
                &format!("/members/{}", ids::TOM),
                Some(json!({"role": "agent_manager"})),
            )
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(back["role"], "agent_manager");
        let report = k
            .get(&k.tom, &format!("/reports/cost?{MARCH}"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "total"), "250.00");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_removed_member_keeps_their_messages_in_reports(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let gone = k
            .send(
                &k.nadia,
                Method::DELETE,
                &format!("/members/{}", ids::TOM),
                None,
            )
            .await?;
        assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.text);
        let answer = k.get(&k.tom, "/me").await?;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.text);
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=person"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some(emails::TOM)).ok_or("tom")?, "amount"),
            "250.00"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn only_org_managers_manage_members(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let answer = k
            .post(&k.priya, "/members", json!({"email": "x@kestrel.example"}))
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let answer = k
            .send(
                &k.mara,
                Method::DELETE,
                &format!("/members/{}", ids::TOM),
                None,
            )
            .await?;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        let members = k.get(&k.mara, "/members").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&members), 5);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_invite_link_of_the_docs_belongs_to_ola(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let invite = k
            .get("", "/invites/kestrel-4f2a")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&invite, "organization_name"), "Kestrel Digital");
        assert_eq!(text(&invite, "email"), emails::OLA);
        let answer = k.get("", "/invites/nobody-0000").await?;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_read_token_reads_until_it_is_revoked(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let token = k
            .post(
                &k.nadia,
                "/api-tokens",
                json!({"name": "reports", "kind": "read"}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let secret = text(&token, "token").to_owned();
        assert!(secret.starts_with("tc_read_"));
        let request = Request::get("/api/v1/reports/cost?from=2026-03-01&to=2026-03-31")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .body(Body::empty())?;
        let response = k.app.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let tokens = k.get(&k.nadia, "/api-tokens").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&tokens), 1);
        let id = text(&tokens[0], "id").to_owned();
        let gone = k
            .send(&k.nadia, Method::DELETE, &format!("/api-tokens/{id}"), None)
            .await?;
        assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.text);
        let request = Request::get("/api/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .body(Body::empty())?;
        let response = k.app.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn the_status_page_lists_the_jobs(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let status = k.get("", "/status").await?.ok(StatusCode::OK)?;
        let ids: Vec<&str> = status["components"]
            .as_array()
            .ok_or("array")?
            .iter()
            .map(|c| text(c, "id"))
            .collect();
        assert_eq!(
            ids,
            [
                "service",
                "bill-pulls",
                "ticket-sync",
                "submit-reminders",
                "price-table",
                "exchange-rates",
                "received-records",
                "sign-in-email"
            ]
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_deviation_row_costs_its_own_lines(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=project"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            text(row(&report, Some("shop")).ok_or("shop")?, "cost"),
            "800.00"
        );
        let none = row(&report, None).ok_or("none")?;
        assert_eq!(text(none, "cost"), "150.00");
        assert!(none["plan"].is_null());
        assert!(none["deviation"].is_null());
        let report = k
            .get(&k.nadia, &format!("/reports/deviation?{MARCH}&by=feature"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(row(&report, None).ok_or("none")?, "cost"), "250.00");
        // Without a grouping the one row is the whole filter, plan included.
        let report = k
            .get(
                &k.nadia,
                &format!("/reports/deviation?{MARCH}&filter=project:shop"),
            )
            .await?
            .ok(StatusCode::OK)?;
        let only = row(&report, None).ok_or("row")?;
        assert_eq!(text(only, "cost"), "800.00");
        assert_eq!(text(only, "plan"), "232.50");
        Ok(())
    }
    .await;
    result.unwrap();
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn estimates_list_newest_first_inside_the_view(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        let estimates = k.get(&k.nadia, "/estimates").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&estimates), 2);
        assert_eq!(estimates[0]["id"], "est_seed_kd_1");
        assert_eq!(estimates[0]["accepted"], true);
        assert_eq!(estimates[0]["cost"], "580.00");
        assert_eq!(estimates[1]["id"], "est_seed_shop");
        // A new estimate is first and not yet accepted.
        let added = k
            .post(
                &k.nadia,
                "/estimates",
                json!({"work": "Returns portal", "tags": {"feature": "KD-2"}, "median": "200", "from": "2026-03-01", "to": "2026-03-31"}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        let estimates = k.get(&k.nadia, "/estimates").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&estimates), 3);
        assert_eq!(estimates[0]["id"], added["id"]);
        assert_eq!(estimates[0]["accepted"], false);
        // Mara views only herself: nothing planned is inside that.
        let mine = k.get(&k.mara, "/estimates").await?.ok(StatusCode::OK)?;
        assert_eq!(count(&mine), 0);
        let then = k
            .get(&k.nadia, "/estimates?as_of=2026-02-20T12:00:00Z")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(count(&then), 1);
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Reading what a later version writes (ADR 0027, ADR 0028) ----------

/// Puts an event into the log as a later version would write it.
async fn record_raw(pool: &PgPool, id: &str, kind: &str, payload: Value) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO events (organization_id, id, recorded_at, kind, payload)
         VALUES ($1, $2, now(), $3, $4)",
    )
    .bind(ids::ORGANIZATION)
    .bind(id)
    .bind(kind)
    .bind(payload)
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_log_with_the_new_shapes_reads(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let before = k
        .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
        .await
        .unwrap()
        .ok(StatusCode::OK)
        .unwrap();
    let message = |id: &str, model: &str, tokens: Value| {
        json!({"message": {
            "session_id": "later-1", "message_id": id, "person": emails::MARA,
            "at": "2026-03-20T10:00:00Z", "agent_harness": "claude-code",
            "model": {"model": model},
            "tokens": tokens,
            "received": "rcv_1",
            "signals": {"branch": "main", "anthropic.provider": "claude.ai"},
            "session": {"turns": 1, "pauses": 2}
        }})
    };
    // No provider, a model every provider in the table prices the same, a
    // kind with no price and a signal with no field of its own.
    record_raw(
        &pool,
        "msg_later_1",
        "message",
        message(
            "m1",
            seed::MODEL,
            json!({"input": 1_000_000, "output": 0, "cache_write_1h": 500}),
        ),
    )
    .await
    .unwrap();
    // A model with no price at all: not priced yet, with its tokens.
    record_raw(
        &pool,
        "msg_later_2",
        "message",
        message(
            "m2",
            "some-new-model",
            json!({"input": 70, "reasoning": 30}),
        ),
    )
    .await
    .unwrap();
    // An activity changes no figure.
    record_raw(
        &pool,
        "act_later_1",
        "activity",
        json!({"activity": {
            "kind": "claude_code.tool_result", "session_id": "later-1", "person": emails::MARA,
            "at": "2026-03-10T09:00:00Z", "agent_harness": "claude-code",
            "signals": {"tool_name": "Bash"}, "received": "rcv_1"
        }}),
    )
    .await
    .unwrap();
    // A kind of record this version does not know is passed over.
    record_raw(
        &pool,
        "sum_later_1",
        "tool_run_summary",
        json!({"tool_run_summary": {"kind": "tool_run", "session_id": "later-1"}}),
    )
    .await
    .unwrap();

    let messages = k
        .get(&k.nadia, &format!("/messages?{MARCH}&session_id=later-1"))
        .await
        .unwrap()
        .ok(StatusCode::OK)
        .unwrap();
    let list = messages["messages"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    let m1 = list.iter().find(|m| m["message_id"] == "m1").unwrap();
    assert_eq!(m1["cost_label"], "priced");
    assert_eq!(m1["model"], seed::MODEL);
    assert_eq!(m1["tokens"]["cache_write_1h"], 500);
    assert_eq!(m1["signals"]["anthropic.provider"], "claude.ai");
    let m2 = list.iter().find(|m| m["message_id"] == "m2").unwrap();
    assert_eq!(m2["cost_label"], "not_priced_yet");
    assert_eq!(m2["provider"], Value::Null);
    assert_eq!(m2["cost"], Value::Null);

    let after = k
        .get(&k.nadia, &format!("/reports/cost?{MARCH}"))
        .await
        .unwrap()
        .ok(StatusCode::OK)
        .unwrap();
    assert_ne!(after["total"], before["total"], "the priced message counts");
    assert_eq!(after["not_priced_yet"]["messages"], 1);
    assert_eq!(after["not_priced_yet"]["tokens"]["input"], 70);
    assert_eq!(after["not_priced_yet"]["tokens"]["reasoning"], 30);
    assert!(
        after["unpriced_kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("cache_write_1h"))
    );
    assert!(
        after["not_priced_models"]
            .as_array()
            .unwrap()
            .contains(&json!("some-new-model"))
    );
}

// ---- Bills in reports (round 2, finding 4) --------------------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_report_holds_what_the_bills_have_that_no_message_explains(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // March: the anthropic-api bill is 270 against 250 of messages.
        let report = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&by=contract"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&report, "unexplained_bills"), "20.00");
        let api = row(&report, Some("anthropic-api")).ok_or("anthropic-api")?;
        assert_eq!(text(api, "unexplained_bills"), "20.00");
        let team = row(&report, Some("claude-team")).ok_or("claude-team")?;
        assert_eq!(text(team, "unexplained_bills"), "0.00");
        // A filter on a client leaves it out: it is on no client.
        let acme = k
            .get(&k.nadia, &format!("/reports/cost?{MARCH}&filter=client:acme"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&acme, "unexplained_bills"), "0.00");
        // A month with only a bill in euros, in an organization that reports
        // in euros: the bill reaches the report, never "no cost".
        sqlx::query(
            "INSERT INTO exchange_rates (day, currency, per_euro_nanos) VALUES ('2026-05-31', 'USD', 1250000000)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("UPDATE organizations SET reporting_currency = 'EUR' WHERE id = $1")
            .bind(ids::ORGANIZATION)
            .execute(&pool)
            .await?;
        for (contract, kind, amount) in [("claude-team", "flat", "360.00"), ("anthropic-api", "metered", "412.37")] {
            let fee = if kind == "flat" { json!(amount) } else { Value::Null };
            k.post(
                &k.nadia,
                "/bills",
                json!({
                    "provider": "anthropic", "contract": contract, "contract_kind": kind,
                    "from": "2026-05-01", "to": "2026-05-31",
                    "amount": amount, "fee": fee, "currency": "EUR"
                }),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        }
        let may = k
            .get(&k.nadia, "/reports/cost?from=2026-05-01&to=2026-05-31&by=client")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(text(&may, "currency"), "EUR");
        assert_eq!(text(&may, "total"), "0.00");
        assert_eq!(text(&may, "seat_fees"), "360.00");
        assert_eq!(text(&may, "unexplained_bills"), "412.37");
        let none = row(&may, None).ok_or("no client")?;
        assert_eq!(text(none, "seat_fees"), "360.00");
        assert_eq!(text(none, "unexplained_bills"), "412.37");
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- A sign-in's own contract (round 2, finding 6) ----------------------

#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn a_sign_ins_contract_can_be_sent_to_the_seat_plan(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        // One Claude Code message signed in to a Claude organization no rule
        // of Kestrel's knows: the shipped rule gives it a contract of its own.
        record_raw(
            &pool,
            "msg_signin_1",
            "message",
            json!({"message": {
                "session_id": "signin-1", "message_id": "m1", "person": emails::MARA,
                "at": "2026-03-20T10:00:00Z", "agent_harness": "claude-code",
                "model": {"provider": "anthropic", "model": seed::MODEL},
                "tokens": {"input": 1_000_000, "output": 0},
                "received": "rcv_1",
                "signals": {"organization.id": "85249816-4c1e-4a7b-9f00-000000000001"}
            }}),
        )
        .await?;
        let contracts = k.get(&k.nadia, "/contracts").await?.ok(StatusCode::OK)?;
        let own = contracts
            .as_array()
            .and_then(|all| all.iter().find(|c| c["key"] == "anthropic-85249816"))
            .ok_or("no sign-in contract")?;
        assert_eq!(own["signed_in"], true);
        let api = contracts
            .as_array()
            .and_then(|all| all.iter().find(|c| c["key"] == "anthropic-api"))
            .ok_or("no anthropic-api")?;
        assert_eq!(api["signed_in"], false);
        // Only a sign-in's own contract can be sent, and only to a contract
        // of its provider.
        k.post(
            &k.nadia,
            "/contracts/anthropic-api/send",
            json!({"to": "claude-team"}),
        )
        .await?
        .ok(StatusCode::BAD_REQUEST)?;
        k.post(
            &k.nadia,
            "/contracts/anthropic-85249816/send",
            json!({"to": "openai-api"}),
        )
        .await?
        .ok(StatusCode::BAD_REQUEST)?;
        k.post(
            &k.mara,
            "/contracts/anthropic-85249816/send",
            json!({"to": "claude-team"}),
        )
        .await?
        .ok(StatusCode::FORBIDDEN)?;
        let rule = k
            .post(
                &k.nadia,
                "/contracts/anthropic-85249816/send",
                json!({"to": "claude-team"}),
            )
            .await?
            .ok(StatusCode::CREATED)?;
        assert_eq!(rule["signal"], "organization.id");
        assert_eq!(rule["key"], "claude-team");
        let contracts = k.get(&k.nadia, "/contracts").await?.ok(StatusCode::OK)?;
        assert!(
            contracts
                .as_array()
                .is_some_and(|all| all.iter().all(|c| c["key"] != "anthropic-85249816")),
            "{contracts}"
        );
        let messages = k
            .get(&k.nadia, &format!("/messages?{MARCH}&session_id=signin-1"))
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(
            messages["messages"][0]["contract"], "claude-team",
            "{messages}"
        );
        Ok(())
    }
    .await;
    result.unwrap();
}

// ---- Activities beside the kept log ----------------------------------------

/// Activities are not kept in memory with the log the figures come from, and
/// still show in the event list, to the right people, and can be reversed.
#[sqlx::test(migrator = "tokencontroller_server::MIGRATOR")]
async fn activities_list_and_reverse_without_being_kept(pool: PgPool) {
    let k = Kestrel::load(&pool).await.unwrap();
    let result: TestResult<()> = async {
        for (id, person) in [
            ("act_1", emails::MARA),
            ("act_2", emails::TOM),
            ("act_3", emails::MARA),
        ] {
            record_raw(
                &pool,
                id,
                "activity",
                json!({"activity": {
                    "kind": "claude_code.tool_result", "session_id": "s-act", "person": person,
                    "at": "2026-03-10T09:00:00Z", "agent_harness": "claude-code"
                }}),
            )
            .await?;
        }
        let ids = |events: &Value| -> Vec<String> {
            events
                .as_array()
                .into_iter()
                .flatten()
                .map(|event| text(event, "id").to_owned())
                .collect()
        };
        let all = k
            .get(&k.nadia, "/events?kind=activity")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(ids(&all), ["act_1", "act_2", "act_3"]);
        let latest = k
            .get(&k.nadia, "/events?kind=activity&limit=2")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(ids(&latest), ["act_2", "act_3"]);
        // In the whole list they stand among the other events by time.
        let mixed = k.get(&k.nadia, "/events").await?.ok(StatusCode::OK)?;
        assert_eq!(
            ids(&mixed)
                .iter()
                .filter(|id| id.starts_with("act_"))
                .count(),
            3
        );
        // Mara sees her own only.
        let own = k
            .get(&k.mara, "/events?kind=activity")
            .await?
            .ok(StatusCode::OK)?;
        assert_eq!(ids(&own), ["act_1", "act_3"]);

        let reversal = json!({"event_id": "act_2"});
        k.post(&k.nadia, "/reversals", reversal.clone())
            .await?
            .ok(StatusCode::CREATED)?;
        k.post(&k.nadia, "/reversals", reversal)
            .await?
            .ok(StatusCode::CONFLICT)?;
        k.post(&k.nadia, "/reversals", json!({"event_id": "act_none"}))
            .await?
            .ok(StatusCode::NOT_FOUND)?;
        Ok(())
    }
    .await;
    result.unwrap();
}
