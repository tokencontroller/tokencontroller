//! Claude Code's `modelPricing` from the Managed Settings API of a Claude
//! Enterprise organization, and the price rows it becomes (ADR 0031, docs:
//! Account > Price table, "From Claude Code's managed settings").
//!
//! [`read`] fetches the mode, the RBAC groups in order and the catch-all,
//! keeping only `modelPricing` from each settings document. [`plan`] turns
//! the rates into the imported rows a contract does not have yet, and lists
//! the clashes with rows the organization entered by hand.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use tokencontroller_core::{
    Currency, Money, PriceAttribute, PriceRow, PriceSource, PriceTable, TagValue, TokenKind,
};
use utoipa::ToSchema;

use super::bills::PullError;
use super::bills::pull::{MAX_PAGES, get_json};
use super::decimal::money_from_json_number;

/// Where the Managed Settings API lives.
pub const BASE_URL: &str = "https://api.anthropic.com";

/// The beta the API is behind.
pub const BETA: &str = "ce-claude-code-managed-settings-2026-10-06";

const API_VERSION: &str = "2023-06-01";

/// The id the catch-all ("Everyone else") is stored under.
pub const DEFAULT_GROUP: &str = "default";

/// The highest multiplier Claude Code takes.
const MAX_MULTIPLIER: Decimal = Decimal::from_parts(10, 0, 0, false, 0);

/// The highest rate per million tokens Claude Code takes.
const MAX_RATE_NANOS: i64 = 10_000 * 1_000_000_000;

const REFUSED: &str = "Anthropic did not accept the Admin API key. The organization's \
     primary owner creates it in claude.ai under Organization settings, API, with the \
     read:claude_code_managed_settings scope. The Managed Settings API is for Claude \
     Enterprise organizations only.";

/// How Claude Code hands out managed settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Everyone gets the organization-wide configuration, which the API does
    /// not return: nothing to import.
    Organization,
    /// Each member gets their first group's configuration, else the
    /// catch-all.
    RbacGroups,
}

impl Mode {
    /// The name stored in `price_connections.mode`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Organization => "organization",
            Self::RbacGroups => "rbac_groups",
        }
    }

    /// The mode for a stored name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Organization, Self::RbacGroups]
            .into_iter()
            .find(|mode| mode.as_str() == name)
    }
}

/// One group's settings as they are kept: only `modelPricing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadGroup {
    /// The RBAC group's id, or [`DEFAULT_GROUP`].
    pub id: String,
    /// `active`, `deleted` or `unknown`; the catch-all is `active`.
    pub status: String,
    /// The `modelPricing` value as Anthropic holds it, if the settings set
    /// one.
    pub model_pricing: Option<serde_json::Value>,
    pub updated_at: Option<OffsetDateTime>,
}

/// What one read of the API gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedSettings {
    pub mode: Mode,
    /// The groups in Anthropic's order, then the catch-all when it is set.
    pub groups: Vec<ReadGroup>,
}

#[derive(Deserialize)]
struct Configuration {
    mode: ModeBody,
    #[serde(default)]
    rbac_group_order: Vec<String>,
}

#[derive(Deserialize)]
struct ModeBody {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GroupSettings {
    rbac_group_status: Status,
    settings: Option<serde_json::Value>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    updated_at: Option<OffsetDateTime>,
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct DefaultSettings {
    settings: Option<serde_json::Value>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    updated_at: Option<OffsetDateTime>,
}

fn request(client: &reqwest::Client, url: String, key: &str) -> reqwest::RequestBuilder {
    client
        .get(url)
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        .header("anthropic-beta", BETA)
}

/// The `modelPricing` of a settings document, never the rest of it.
fn model_pricing(settings: Option<serde_json::Value>) -> Option<serde_json::Value> {
    match settings {
        Some(serde_json::Value::Object(mut fields)) => fields.remove("modelPricing"),
        _ => None,
    }
}

/// Reads the mode, each RBAC group in `rbac_group_order` and the catch-all.
/// A group outside the order reaches no member and is left out. In
/// organization mode no group is read, since none applies.
///
/// # Errors
///
/// [`PullError::Unauthorized`] for a key Anthropic refuses, which includes
/// an organization not on the beta (Anthropic answers 404 then), and the
/// other [`PullError`]s when Anthropic fails or answers with something else.
pub async fn read(
    client: &reqwest::Client,
    base_url: &str,
    key: &str,
) -> Result<ManagedSettings, PullError> {
    let base = format!(
        "{}/v1/organizations/claude_code/managed_settings",
        base_url.trim_end_matches('/')
    );
    let configuration: Configuration = get_json(
        request(client, format!("{base}/configuration"), key),
        REFUSED,
    )
    .await
    .map_err(not_found_is_refused)?;
    let mode = match configuration.mode.kind.as_str() {
        "organization" => Mode::Organization,
        "rbac_groups" => Mode::RbacGroups,
        other => {
            return Err(PullError::Format(format!(
                "Anthropic reports the managed settings mode {other:?}, which Token \
                 Controller does not know"
            )));
        }
    };
    if mode == Mode::Organization {
        return Ok(ManagedSettings {
            mode,
            groups: Vec::new(),
        });
    }
    if configuration.rbac_group_order.len() > MAX_PAGES {
        return Err(PullError::Format(format!(
            "Anthropic lists more than {MAX_PAGES} groups in order"
        )));
    }
    let mut groups = Vec::new();
    for id in &configuration.rbac_group_order {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(PullError::Format(format!(
                "Anthropic lists the group id {id:?}, which is not an RBAC group id"
            )));
        }
        let url = format!("{base}/rbac_groups/{id}");
        let group: GroupSettings = match get_json(request(client, url, key), REFUSED).await {
            Err(PullError::Provider { status: 404, .. }) => continue,
            other => other?,
        };
        groups.push(ReadGroup {
            id: id.clone(),
            status: group.rbac_group_status.kind,
            model_pricing: model_pricing(group.settings),
            updated_at: group.updated_at,
        });
    }
    let default: DefaultSettings = get_json(
        request(client, format!("{base}/rbac_group_default"), key),
        REFUSED,
    )
    .await?;
    if default.settings.is_some() {
        groups.push(ReadGroup {
            id: DEFAULT_GROUP.to_owned(),
            status: "active".to_owned(),
            model_pricing: model_pricing(default.settings),
            updated_at: default.updated_at,
        });
    }
    Ok(ManagedSettings { mode, groups })
}

/// Anthropic answers 404 without the beta for an organization that is not
/// on it, or is not on Enterprise: the key cannot read managed settings.
fn not_found_is_refused(error: PullError) -> PullError {
    match error {
        PullError::Provider { status: 404, .. } => PullError::Unauthorized(REFUSED.to_owned()),
        other => other,
    }
}

/// One model's four rates, US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub input: Money,
    pub output: Money,
    pub cache_read: Money,
    pub cache_write: Money,
}

impl Rates {
    /// The rate for a token kind: every cache write kind takes
    /// `cacheWrite`, as in Claude Code. `None` for other kinds.
    fn of(&self, kind: &TokenKind) -> Option<Money> {
        match kind.as_str() {
            "input" => Some(self.input),
            "output" => Some(self.output),
            "cache_read" => Some(self.cache_read),
            other if other.starts_with("cache_write") => Some(self.cache_write),
            _ => None,
        }
    }
}

/// `modelPricing` read the way Claude Code reads it: a row or a multiplier
/// it cannot read is dropped and the rest kept.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelPricing {
    pub multiplier: Option<Decimal>,
    pub overrides: BTreeMap<String, Rates>,
}

impl ModelPricing {
    /// Reads a stored `modelPricing` value.
    #[must_use]
    pub fn read(value: &serde_json::Value) -> Self {
        let multiplier = value
            .get("multiplier")
            .and_then(serde_json::Value::as_number)
            .and_then(|number| number.to_string().parse::<Decimal>().ok())
            .filter(|multiplier| *multiplier > Decimal::ZERO && *multiplier <= MAX_MULTIPLIER);
        let overrides = value
            .get("overrides")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(model, rates)| Some((model.clone(), read_rates(rates)?)))
            .collect();
        Self {
            multiplier,
            overrides,
        }
    }

    /// The override for a model: its own key, else the key it is a dated
    /// version of (`claude-sonnet-4-6` for `claude-sonnet-4-6-20260115`).
    fn override_for(&self, model: &str) -> Option<&Rates> {
        self.overrides.get(model).or_else(|| {
            let (base, date) = model.rsplit_once('-')?;
            let dated = date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit());
            dated.then(|| self.overrides.get(base)).flatten()
        })
    }

    /// Whether it changes any price.
    fn is_empty(&self) -> bool {
        self.multiplier
            .is_none_or(|multiplier| multiplier == Decimal::ONE)
            && self.overrides.is_empty()
    }
}

fn read_rates(value: &serde_json::Value) -> Option<Rates> {
    let rate = |name: &str| {
        let number = value.get(name)?.as_number()?;
        let money = money_from_json_number(number, Currency::USD).ok()?;
        (0..=MAX_RATE_NANOS)
            .contains(&money.nanos())
            .then_some(money)
    };
    Some(Rates {
        input: rate("input")?,
        output: rate("output")?,
        cache_read: rate("cacheRead")?,
        cache_write: rate("cacheWrite")?,
    })
}

/// A price times a multiplier, to the nano-unit.
fn times(price: Money, multiplier: Option<Decimal>) -> Money {
    let Some(multiplier) = multiplier else {
        return price;
    };
    let Some(nanos) = Decimal::from(price.nanos())
        .checked_mul(multiplier)
        .map(|nanos| nanos.round_dp_with_strategy(0, RoundingStrategy::MidpointNearestEven))
    else {
        return price;
    };
    i64::try_from(nanos).map_or(price, |nanos| Money::from_nanos(nanos, price.currency()))
}

/// The kinds an override sets for a model the table does not know.
const OVERRIDE_KINDS: [&str; 6] = [
    "input",
    "output",
    "cache_read",
    "cache_write",
    "cache_write_5m",
    "cache_write_1h",
];

/// One set of rates the import writes rows for.
#[derive(Debug, Clone)]
pub struct Scope {
    /// The group's id, for the clash list.
    pub group: String,
    /// The attribute value its people hold; `None` for the catch-all.
    pub attribute: Option<PriceAttribute>,
    /// Its rates; `None` when its settings set no `modelPricing`.
    pub pricing: Option<ModelPricing>,
    /// The day its settings last changed.
    pub from: Date,
}

/// A rate the import left alone because a row entered by hand applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Clash {
    /// The group's id, or `default` for everyone else.
    pub group: String,
    pub model: String,
    #[schema(value_type = String, example = "input")]
    pub kind: TokenKind,
    /// The imported rate, per million tokens.
    pub imported: String,
    /// The rate of the row entered by hand, per million tokens.
    pub yours: String,
}

/// A price and the day it is valid from.
type Dated = (Money, Date);

/// The latest row of each model and kind among `rows`.
fn latest<'a>(rows: impl Iterator<Item = &'a PriceRow>) -> BTreeMap<(String, TokenKind), Dated> {
    let mut out: BTreeMap<(String, TokenKind), Dated> = BTreeMap::new();
    for row in rows {
        let key = (row.model.clone(), row.kind.clone());
        if out
            .get(&key)
            .is_none_or(|(_, from)| *from <= row.valid_from)
        {
            out.insert(key, (row.per_million, row.valid_from));
        }
    }
    out
}

/// The price of a model and kind among `prices`, or of the kind it is priced
/// as when it has none (a cache write and a 5-minute cache write), as the
/// core reads the table.
fn aliased<'a>(
    prices: &'a BTreeMap<(String, TokenKind), Dated>,
    model: &str,
    kind: &TokenKind,
) -> Option<&'a Dated> {
    prices.get(&(model.to_owned(), kind.clone())).or_else(|| {
        kind.priced_as()
            .and_then(|alias| prices.get(&(model.to_owned(), alias)))
    })
}

/// Every model and kind a scope may need a row for.
fn targets(
    managed: &BTreeMap<(String, TokenKind), Dated>,
    imported: &BTreeMap<(String, TokenKind), Dated>,
    pricing: &ModelPricing,
) -> BTreeSet<(String, TokenKind)> {
    let mut out: BTreeSet<(String, TokenKind)> = managed.keys().cloned().collect();
    out.extend(imported.keys().cloned());
    // An override also covers the dated versions of its model.
    let overridden: BTreeSet<&String> = pricing
        .overrides
        .keys()
        .chain(
            managed
                .keys()
                .map(|(model, _)| model)
                .filter(|model| pricing.override_for(model).is_some()),
        )
        .collect();
    for model in overridden {
        for kind in OVERRIDE_KINDS {
            if let Ok(kind) = TokenKind::new(kind) {
                out.insert((model.clone(), kind));
            }
        }
    }
    out
}

/// `scopes`, and a scope for each group or catch-all with imported rows on
/// the contract that is no longer among them, with the rates that now apply
/// to its people from `today`; and which of them are former ones.
fn with_former(
    table: &PriceTable,
    provider: &str,
    contract: &TagValue,
    scopes: &[Scope],
    today: Date,
) -> (Vec<Scope>, BTreeSet<Option<PriceAttribute>>) {
    let mut scopes = scopes.to_vec();
    let imported_to: BTreeSet<Option<PriceAttribute>> = table
        .rows()
        .filter(|row| {
            row.source == PriceSource::Imported
                && row.provider == provider
                && row.contract.as_ref() == Some(contract)
        })
        .map(|row| row.attribute.clone())
        .collect();
    let catch_all_pricing = scopes
        .iter()
        .find(|scope| scope.attribute.is_none())
        .and_then(|scope| scope.pricing.clone());
    let mut former = BTreeSet::new();
    for attribute in imported_to {
        if scopes.iter().any(|scope| scope.attribute == attribute) {
            continue;
        }
        former.insert(attribute.clone());
        scopes.push(Scope {
            group: attribute.as_ref().map_or_else(
                || DEFAULT_GROUP.to_owned(),
                |attribute| format!("{}: {}", attribute.name, attribute.key),
            ),
            pricing: if attribute.is_some() {
                catch_all_pricing.clone()
            } else {
                None
            },
            attribute,
            from: today,
        });
    }
    (scopes, former)
}

/// The imported rows a contract needs so that each scope's people are
/// priced at its rates, and the clashes left alone (ADR 0031).
///
/// For each Claude model of the provider and each kind: the override's rate,
/// else the managed price, times the multiplier. A rate already in force
/// among the scope's imported rows is not written again; a scope that never
/// had imported rows gets none for a rate equal to the managed price, unless
/// it is a group and the catch-all has an imported row for that model and
/// kind: Claude Code gives a group's members the group's settings instead of
/// the catch-all's, so the group needs its own row there. A rate of a model
/// and kind with a row the organization entered by hand, for the contract or
/// for every contract, is a clash and is not written.
///
/// A group or catch-all that still has imported rows on the contract but is
/// no longer among `scopes` (deleted at Anthropic, unmapped, cleared) goes
/// back from `today` to the rates that now apply to its people: the
/// catch-all's for a former group, the managed price for the catch-all.
#[must_use]
pub fn plan(
    table: &PriceTable,
    provider: &str,
    contract: &TagValue,
    scopes: &[Scope],
    today: Date,
) -> (Vec<PriceRow>, Vec<Clash>) {
    let (scopes, former) = with_former(table, provider, contract, scopes, today);
    let scopes = scopes.as_slice();
    let managed = latest(table.rows().filter(|row| {
        row.source == PriceSource::Managed
            && row.provider == provider
            && row.contract.is_none()
            && row.attribute.is_none()
            && row.model.starts_with("claude-")
    }));
    // Rows entered by hand that apply by the import day; a later one wins
    // from its own day anyway.
    let hand = latest(table.rows().filter(|row| {
        row.source == PriceSource::Organization
            && row.provider == provider
            && row.contract.as_ref().is_none_or(|own| own == contract)
            && row.valid_from <= today
    }));
    let mut rows = Vec::new();
    let mut clashes = Vec::new();
    // What the catch-all prices by import, so a group knows where it needs
    // its own row; the catch-all goes first to fill it.
    let mut catch_all: BTreeSet<(String, TokenKind)> = latest(table.rows().filter(|row| {
        row.source == PriceSource::Imported
            && row.provider == provider
            && row.contract.as_ref() == Some(contract)
            && row.attribute.is_none()
    }))
    .into_keys()
    .collect();
    let ordered = scopes
        .iter()
        .filter(|scope| scope.attribute.is_none())
        .chain(scopes.iter().filter(|scope| scope.attribute.is_some()));
    for scope in ordered {
        let imported = latest(table.rows().filter(|row| {
            row.source == PriceSource::Imported
                && row.provider == provider
                && row.contract.as_ref() == Some(contract)
                && row.attribute == scope.attribute
        }));
        let empty = ModelPricing::default();
        let pricing = scope.pricing.as_ref().unwrap_or(&empty);
        for (model, kind) in targets(&managed, &imported, pricing) {
            let base = aliased(&managed, &model, &kind);
            let desired: Option<Dated> =
                match pricing.override_for(&model).and_then(|r| r.of(&kind)) {
                    Some(rate) => Some((times(rate, pricing.multiplier), scope.from)),
                    None => base.map(|(price, from)| {
                        (times(*price, pricing.multiplier), (*from).max(scope.from))
                    }),
                };
            let Some((price, from)) = desired else {
                continue;
            };
            let existing = imported.get(&(model.clone(), kind.clone()));
            if existing.is_none() && former.contains(&scope.attribute) {
                // A former scope only takes back rates it had.
                continue;
            }
            let same_as_managed = base.is_some_and(|(managed, _)| *managed == price);
            let key = (model.clone(), kind.clone());
            let only_against_catch_all = existing.is_none()
                && (pricing.is_empty() || same_as_managed)
                && scope.attribute.is_some()
                && catch_all.contains(&key);
            if existing.is_some_and(|(current, _)| *current == price)
                || (existing.is_none()
                    && (pricing.is_empty() || same_as_managed)
                    && !only_against_catch_all)
            {
                continue;
            }
            if let Some((yours, _)) = aliased(&hand, &model, &kind) {
                if only_against_catch_all {
                    // The row entered by hand already wins over the catch-all.
                    continue;
                }
                clashes.push(Clash {
                    group: scope.group.clone(),
                    model,
                    kind,
                    imported: crate::events::json::money_exact(price),
                    yours: crate::events::json::money_exact(*yours),
                });
                continue;
            }
            let valid_from = existing.map_or(from, |(_, since)| from.max(*since));
            if scope.attribute.is_none() {
                catch_all.insert(key);
            }
            rows.push(PriceRow {
                provider: provider.to_owned(),
                model,
                kind,
                per_million: price,
                valid_from,
                source: PriceSource::Imported,
                contract: Some(contract.clone()),
                attribute: scope.attribute.clone(),
            });
        }
    }
    (rows, clashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;
    use tokencontroller_core::{TagName, Tags};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn usd(text: &str) -> Money {
        Money::parse(text, Currency::USD).unwrap()
    }

    fn kind(name: &str) -> TokenKind {
        TokenKind::new(name).unwrap()
    }

    fn managed(model: &str, kind_name: &str, price: &str) -> PriceRow {
        PriceRow {
            provider: "anthropic".to_owned(),
            model: model.to_owned(),
            kind: kind(kind_name),
            per_million: usd(price),
            valid_from: date!(2025 - 01 - 01),
            source: PriceSource::Managed,
            contract: None,
            attribute: None,
        }
    }

    fn table() -> PriceTable {
        let mut table = PriceTable::new(Currency::USD);
        for (model, input, output) in [
            ("claude-sonnet-4-6", "3", "15"),
            ("claude-haiku-4-5", "1", "5"),
            ("claude-haiku-4-5-20251001", "1", "5"),
        ] {
            table.insert(managed(model, "input", input)).unwrap();
            table.insert(managed(model, "output", output)).unwrap();
        }
        table.insert(managed("gpt-5", "input", "1.25")).unwrap();
        table
    }

    fn contract() -> TagValue {
        TagValue::new("claude-enterprise").unwrap()
    }

    fn platform() -> PriceAttribute {
        PriceAttribute {
            name: TagName::new("team").unwrap(),
            key: TagValue::new("platform").unwrap(),
        }
    }

    fn scope(attribute: Option<PriceAttribute>, pricing: &serde_json::Value) -> Scope {
        Scope {
            group: attribute
                .as_ref()
                .map_or_else(|| DEFAULT_GROUP.to_owned(), |_| "rbac_group_01".to_owned()),
            attribute,
            pricing: Some(ModelPricing::read(pricing)),
            from: date!(2026 - 12 - 01),
        }
    }

    fn priced(rows: &[PriceRow]) -> BTreeMap<(String, String), String> {
        rows.iter()
            .map(|row| {
                (
                    (row.model.clone(), row.kind.as_str().to_owned()),
                    crate::events::json::money_exact(row.per_million),
                )
            })
            .collect()
    }

    #[test]
    fn model_pricing_reads_like_claude_code() {
        let pricing = ModelPricing::read(&serde_json::json!({
            "multiplier": 0.85,
            "overrides": {
                "claude-sonnet-4-6": {"input": 2.4, "output": 12, "cacheRead": 0.24, "cacheWrite": 3},
                "claude-broken": {"input": 1, "output": 2},
                "claude-negative": {"input": -1, "output": 2, "cacheRead": 0, "cacheWrite": 0}
            }
        }));
        assert_eq!(pricing.multiplier, Some(Decimal::new(85, 2)));
        assert_eq!(
            pricing.overrides.keys().collect::<Vec<_>>(),
            vec!["claude-sonnet-4-6"]
        );
        assert_eq!(
            ModelPricing::read(&serde_json::json!({"multiplier": 11})).multiplier,
            None
        );
        assert_eq!(
            ModelPricing::read(&serde_json::json!({"multiplier": 0})).multiplier,
            None
        );
    }

    #[test]
    fn an_override_and_a_multiplier_become_rows_of_the_contract() {
        let (rows, clashes) = plan(
            &table(),
            "anthropic",
            &contract(),
            &[scope(
                None,
                &serde_json::json!({
                    "multiplier": 0.5,
                    "overrides": {"claude-haiku-4-5": {"input": 0.8, "output": 4, "cacheRead": 0.08, "cacheWrite": 1}}
                }),
            )],
            date!(2026 - 12 - 05),
        );
        assert!(clashes.is_empty());
        let priced = priced(&rows);
        let get = |model: &str, kind: &str| priced[&(model.to_owned(), kind.to_owned())].clone();
        // The multiplier on the managed price of a model with no override.
        assert_eq!(get("claude-sonnet-4-6", "input"), "1.5");
        assert_eq!(get("claude-sonnet-4-6", "output"), "7.5");
        // The override, times the multiplier, also for the dated version.
        assert_eq!(get("claude-haiku-4-5", "input"), "0.4");
        assert_eq!(get("claude-haiku-4-5-20251001", "output"), "2");
        assert_eq!(get("claude-haiku-4-5-20251001", "cache_read"), "0.04");
        assert_eq!(get("claude-haiku-4-5", "cache_write_1h"), "0.5");
        // Not Claude, not touched.
        assert!(!priced.keys().any(|(model, _)| model == "gpt-5"));
        assert!(rows.iter().all(|row| {
            row.source == PriceSource::Imported
                && row.contract == Some(contract())
                && row.attribute.is_none()
                && row.valid_from == date!(2026 - 12 - 01)
        }));
    }

    #[test]
    fn a_group_keeps_list_price_where_only_the_catch_all_sets_a_multiplier() {
        // Claude Code gives a group's members the group's settings instead
        // of the catch-all's, so the group gets its own row wherever the
        // catch-all has one, also when the group is listed first.
        let (rows, clashes) = plan(
            &table(),
            "anthropic",
            &contract(),
            &[
                scope(
                    Some(platform()),
                    &serde_json::json!({"overrides": {"claude-sonnet-4-6": {"input": 2.4, "output": 12, "cacheRead": 0.24, "cacheWrite": 3}}}),
                ),
                Scope {
                    pricing: None,
                    ..scope(
                        Some(PriceAttribute {
                            name: TagName::new("team").unwrap(),
                            key: TagValue::new("data").unwrap(),
                        }),
                        &serde_json::json!({}),
                    )
                },
                scope(None, &serde_json::json!({"multiplier": 0.85})),
            ],
            date!(2026 - 12 - 05),
        );
        assert!(clashes.is_empty());
        let of = |team: Option<&str>, model: &str, kind: &str| {
            rows.iter()
                .find(|row| {
                    row.attribute.as_ref().map(|a| a.key.as_str()) == team
                        && row.model == model
                        && row.kind.as_str() == kind
                })
                .map(|row| crate::events::json::money_exact(row.per_million))
        };
        assert_eq!(
            of(None, "claude-haiku-4-5", "input").as_deref(),
            Some("0.85")
        );
        assert_eq!(
            of(Some("platform"), "claude-haiku-4-5", "input").as_deref(),
            Some("1")
        );
        assert_eq!(
            of(Some("platform"), "claude-sonnet-4-6", "input").as_deref(),
            Some("2.4")
        );
        assert_eq!(
            of(Some("data"), "claude-haiku-4-5", "output").as_deref(),
            Some("5")
        );
        assert_eq!(
            of(Some("data"), "claude-sonnet-4-6", "input").as_deref(),
            Some("3")
        );
    }

    fn input_price(
        table: &PriceTable,
        team: Option<&str>,
        model: &str,
        day: Date,
    ) -> Option<String> {
        let mut person = Tags::new();
        if let Some(team) = team {
            person.insert(TagName::new("team").unwrap(), TagValue::new(team).unwrap());
        }
        table
            .price_for(
                "anthropic",
                model,
                &kind("input"),
                day,
                Some(&contract()),
                &person,
            )
            .map(crate::events::json::money_exact)
    }

    #[test]
    fn a_deleted_group_and_a_cleared_catch_all_go_back_to_the_rates_that_apply() {
        let mut table = table();
        let group = scope(
            Some(platform()),
            &serde_json::json!({"overrides": {"claude-sonnet-4-6": {"input": 2.4, "output": 12, "cacheRead": 0.24, "cacheWrite": 3}}}),
        );
        let catch_all = scope(None, &serde_json::json!({"multiplier": 0.85}));
        let (rows, _) = plan(
            &table,
            "anthropic",
            &contract(),
            &[group, catch_all.clone()],
            date!(2026 - 12 - 01),
        );
        for row in rows {
            table.insert(row).unwrap();
        }
        assert_eq!(
            input_price(
                &table,
                Some("platform"),
                "claude-sonnet-4-6",
                date!(2026 - 12 - 06)
            )
            .as_deref(),
            Some("2.4")
        );

        // The group is deleted: its people get the catch-all's rates from that day.
        let (rows, _) = plan(
            &table,
            "anthropic",
            &contract(),
            &[catch_all],
            date!(2026 - 12 - 05),
        );
        assert!(rows.iter().all(
            |row| row.valid_from == date!(2026 - 12 - 05) && row.attribute == Some(platform())
        ));
        for row in rows {
            table.insert(row).unwrap();
        }
        assert_eq!(
            input_price(
                &table,
                Some("platform"),
                "claude-sonnet-4-6",
                date!(2026 - 12 - 04)
            )
            .as_deref(),
            Some("2.4")
        );
        assert_eq!(
            input_price(
                &table,
                Some("platform"),
                "claude-sonnet-4-6",
                date!(2026 - 12 - 06)
            )
            .as_deref(),
            Some("2.55")
        );
        assert_eq!(
            input_price(
                &table,
                Some("platform"),
                "claude-haiku-4-5",
                date!(2026 - 12 - 06)
            )
            .as_deref(),
            Some("0.85")
        );

        // The catch-all goes too: everyone is back at the managed price.
        let (rows, _) = plan(&table, "anthropic", &contract(), &[], date!(2026 - 12 - 07));
        for row in rows {
            table.insert(row).unwrap();
        }
        for team in [None, Some("platform")] {
            assert_eq!(
                input_price(&table, team, "claude-sonnet-4-6", date!(2026 - 12 - 08)).as_deref(),
                Some("3")
            );
            assert_eq!(
                input_price(&table, team, "claude-haiku-4-5", date!(2026 - 12 - 08)).as_deref(),
                Some("1")
            );
        }
        // Nothing more to write.
        assert!(
            plan(&table, "anthropic", &contract(), &[], date!(2026 - 12 - 09))
                .0
                .is_empty()
        );
    }

    #[test]
    fn importing_again_writes_nothing_and_a_removed_rate_goes_back_to_the_managed_price() {
        let mut table = table();
        let first = scope(
            Some(platform()),
            &serde_json::json!({"overrides": {"claude-sonnet-4-6": {"input": 2.4, "output": 12, "cacheRead": 0.24, "cacheWrite": 3}}}),
        );
        let (rows, _) = plan(
            &table,
            "anthropic",
            &contract(),
            std::slice::from_ref(&first),
            date!(2026 - 12 - 05),
        );
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().all(|row| row.attribute == Some(platform())));
        for row in rows {
            table.insert(row).unwrap();
        }
        let (again, _) = plan(
            &table,
            "anthropic",
            &contract(),
            std::slice::from_ref(&first),
            date!(2026 - 12 - 05),
        );
        assert!(again.is_empty());
        let removed = Scope {
            pricing: None,
            from: date!(2026 - 12 - 20),
            ..first
        };
        let (back, _) = plan(
            &table,
            "anthropic",
            &contract(),
            &[removed],
            date!(2026 - 12 - 05),
        );
        let priced = priced(&back);
        assert_eq!(
            priced[&("claude-sonnet-4-6".to_owned(), "input".to_owned())],
            "3"
        );
        assert_eq!(
            priced[&("claude-sonnet-4-6".to_owned(), "output".to_owned())],
            "15"
        );
        assert!(
            back.iter()
                .all(|row| row.valid_from == date!(2026 - 12 - 20))
        );
        // Kinds the table has no managed price for are left as they were.
        assert_eq!(back.len(), 2);
    }

    #[test]
    fn a_hand_cache_write_clashes_with_both_cache_writes_and_a_later_hand_row_does_not() {
        let mut table = table();
        let mut yours = managed("claude-haiku-4-5", "cache_write", "1.1");
        yours.source = PriceSource::Organization;
        table.insert(yours).unwrap();
        let mut later = managed("claude-haiku-4-5", "input", "0.5");
        later.source = PriceSource::Organization;
        later.valid_from = date!(2027 - 01 - 01);
        table.insert(later).unwrap();
        let (rows, clashes) = plan(
            &table,
            "anthropic",
            &contract(),
            &[scope(
                None,
                &serde_json::json!({"overrides": {"claude-haiku-4-5": {"input": 0.8, "output": 4, "cacheRead": 0.08, "cacheWrite": 1}}}),
            )],
            date!(2026 - 12 - 05),
        );
        let kinds: Vec<_> = clashes
            .iter()
            .filter(|clash| clash.model == "claude-haiku-4-5")
            .map(|clash| clash.kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["cache_write", "cache_write_5m"]);
        let priced = priced(&rows);
        assert_eq!(
            priced[&("claude-haiku-4-5".to_owned(), "input".to_owned())],
            "0.8"
        );
        assert!(
            !priced.contains_key(&("claude-haiku-4-5".to_owned(), "cache_write_5m".to_owned()))
        );
    }

    #[test]
    fn a_row_entered_by_hand_is_a_clash_and_is_left_alone() {
        let mut table = table();
        let mut yours = managed("claude-sonnet-4-6", "input", "2.10");
        yours.source = PriceSource::Organization;
        table.insert(yours).unwrap();
        let mut other_contract = managed("claude-sonnet-4-6", "output", "9");
        other_contract.source = PriceSource::Organization;
        other_contract.contract = Some(TagValue::new("anthropic-api").unwrap());
        table.insert(other_contract).unwrap();
        let (rows, clashes) = plan(
            &table,
            "anthropic",
            &contract(),
            &[scope(None, &serde_json::json!({"multiplier": 0.9}))],
            date!(2026 - 12 - 05),
        );
        assert_eq!(
            clashes,
            vec![Clash {
                group: DEFAULT_GROUP.to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
                kind: kind("input"),
                imported: "2.7".to_owned(),
                yours: "2.1".to_owned(),
            }]
        );
        let priced = priced(&rows);
        assert!(!priced.contains_key(&("claude-sonnet-4-6".to_owned(), "input".to_owned())));
        // A hand row of another contract does not clash.
        assert_eq!(
            priced[&("claude-sonnet-4-6".to_owned(), "output".to_owned())],
            "13.5"
        );
    }

    #[test]
    fn a_multiplier_of_one_writes_nothing() {
        let (rows, clashes) = plan(
            &table(),
            "anthropic",
            &contract(),
            &[scope(None, &serde_json::json!({"multiplier": 1}))],
            date!(2026 - 12 - 05),
        );
        assert!(rows.is_empty() && clashes.is_empty());
    }

    fn fixture(name: &str) -> serde_json::Value {
        let text = match name {
            "configuration" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/prices/managed_settings_configuration.json"
            )),
            "group" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/prices/managed_settings_rbac_group.json"
            )),
            "default" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/prices/managed_settings_rbac_group_default.json"
            )),
            "organization" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/prices/managed_settings_configuration_organization.json"
            )),
            _ => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/prices/managed_settings_error_not_found.json"
            )),
        };
        serde_json::from_str(text).unwrap()
    }

    async fn serve(server: &MockServer, at: &str, status: u16, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(format!(
                "/v1/organizations/claude_code/managed_settings{at}"
            )))
            .and(header("x-api-key", "sk-ant-api01-test"))
            .and(header("anthropic-beta", BETA))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn reads_each_group_in_order_and_the_catch_all_keeping_only_model_pricing() {
        let server = MockServer::start().await;
        serve(&server, "/configuration", 200, fixture("configuration")).await;
        serve(
            &server,
            "/rbac_groups/rbac_group_012rppKaSVsmTo6NqRDXQXNF",
            200,
            fixture("group"),
        )
        .await;
        serve(
            &server,
            "/rbac_groups/rbac_group_01Gone",
            404,
            fixture("not_found"),
        )
        .await;
        serve(&server, "/rbac_group_default", 200, fixture("default")).await;
        let client = crate::integrations::http::client().unwrap();
        let read = read(&client, &server.uri(), "sk-ant-api01-test")
            .await
            .unwrap();
        assert_eq!(read.mode, Mode::RbacGroups);
        let ids: Vec<&str> = read.groups.iter().map(|group| group.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["rbac_group_012rppKaSVsmTo6NqRDXQXNF", DEFAULT_GROUP]
        );
        let pricing = read.groups[0].model_pricing.as_ref().unwrap();
        assert_eq!(pricing["overrides"]["claude-sonnet-4-6"]["input"], 2.4);
        assert!(
            read.groups[0]
                .model_pricing
                .as_ref()
                .unwrap()
                .get("permissions")
                .is_none()
        );
        assert_eq!(
            read.groups[1].model_pricing,
            Some(serde_json::json!({"multiplier": 0.85}))
        );
    }

    #[tokio::test]
    async fn organization_mode_reads_no_group() {
        let server = MockServer::start().await;
        serve(&server, "/configuration", 200, fixture("organization")).await;
        let client = crate::integrations::http::client().unwrap();
        let read = read(&client, &server.uri(), "sk-ant-api01-test")
            .await
            .unwrap();
        assert_eq!(read.mode, Mode::Organization);
        assert!(read.groups.is_empty());
    }

    #[tokio::test]
    async fn a_refused_key_and_a_missing_beta_say_what_to_fix() {
        let server = MockServer::start().await;
        serve(&server, "/configuration", 404, fixture("not_found")).await;
        let client = crate::integrations::http::client().unwrap();
        let error = read(&client, &server.uri(), "sk-ant-api01-test")
            .await
            .unwrap_err();
        assert!(
            matches!(&error, PullError::Unauthorized(text) if text.contains("read:claude_code_managed_settings"))
        );
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "30"))
            .mount(&server)
            .await;
        assert!(matches!(
            read(&client, &server.uri(), "sk-ant-api01-test").await,
            Err(PullError::RateLimited { .. })
        ));
    }
}
