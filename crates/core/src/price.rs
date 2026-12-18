//! The price table (source record 6) and the cost of one message
//! (formula 1).
//!
//! `C(e) = Σ over kinds k with a price: tokens_k(e) × p(c(e), provider(e),
//! model(e), k, as of t(e))`. The contract's own row wins over the
//! organization's, which wins over the managed table. A message with no
//! provider is priced when every provider in the table charges the same for
//! its model. A message with no counts is a count error; one the table
//! cannot price is "not priced yet". Neither is ever a silent zero. A kind
//! with tokens and no price is listed and leaves the rest priced. A message
//! that says which region it ran in is priced at that region's row where
//! the table has one ([`regional_names`]); one that says which service
//! tier served it, such as `batch`, only at that tier's rows
//! ([`priced_names`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};

use crate::message::{Message, ModelRef};
use crate::money::{Currency, Money, MoneyError};
use crate::tags::{TagName, TagValue, Tags};
use crate::tokens::{TokenCounts, TokenKind};

/// Tokens a price is quoted for.
const TOKENS_PER_PRICE: i128 = 1_000_000;

/// Who put a row in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceSource {
    /// The managed table the hosted service pulls in, or the file a
    /// self-hosted service brings.
    Managed,
    /// A row imported from a source the organization connected, such as
    /// Claude Code's managed settings (ADR 0031). It wins over a managed
    /// row and loses to one the organization entered.
    Imported,
    /// A row the organization added or overrode by hand. It wins over a
    /// managed or imported row.
    Organization,
}

/// One row of the price table: the price per million tokens of one kind of
/// one model from a date on, optionally only under one contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceRow {
    pub provider: String,
    pub model: String,
    pub kind: TokenKind,
    pub per_million: Money,
    pub valid_from: Date,
    #[serde(default = "managed")]
    pub source: PriceSource,
    /// The contract whose own price this is. It wins over every row
    /// without a contract, for messages under that contract only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<TagValue>,
    /// The attribute value a message's person must hold on the message's
    /// day for the row to count, such as `team: platform` (ADR 0031).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<PriceAttribute>,
}

/// An attribute value a price row is limited to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PriceAttribute {
    pub name: TagName,
    pub key: TagValue,
}

impl PriceAttribute {
    /// Whether a person's tags on a day hold this value.
    #[must_use]
    pub fn held_in(&self, tags: &Tags) -> bool {
        tags.get(&self.name) == Some(&self.key)
    }
}

const fn managed() -> PriceSource {
    PriceSource::Managed
}

impl PriceRow {
    /// The model the row prices.
    #[must_use]
    pub fn model_ref(&self) -> ModelRef {
        ModelRef::new(&self.provider, &self.model)
    }
}

/// The model a message is priced as: who charges for it when the sender
/// or the contract says, its name, and the region it ran in and the
/// service tier that served it when the sender says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced<'a> {
    pub provider: Option<&'a str>,
    pub model: &'a str,
    pub region: Option<&'a str>,
    pub tier: Option<&'a str>,
}

impl<'a> Priced<'a> {
    /// A model under a provider when known, in no region.
    #[must_use]
    pub const fn model(provider: Option<&'a str>, model: &'a str) -> Self {
        Self {
            provider,
            model,
            region: None,
            tier: None,
        }
    }

    /// The same model in a region.
    #[must_use]
    pub const fn in_region(self, region: Option<&'a str>) -> Self {
        Self { region, ..self }
    }

    /// The same model served by a service tier.
    #[must_use]
    pub const fn in_tier(self, tier: Option<&'a str>) -> Self {
        Self { tier, ..self }
    }
}

/// Service tier names that mean the standard price: Anthropic's
/// `standard`, `OpenAI`'s `default` and `auto`, `OpenAI`'s undiscounted
/// completion window `soonest`, and the like.
pub const STANDARD_TIERS: [&str; 7] = [
    "standard",
    "standard_only",
    "default",
    "auto",
    "on_demand",
    "scale",
    "soonest",
];

/// The tier a service tier name is priced as: `None` for a standard one,
/// `fast` for `OpenAI`'s `priority` (its old name for Fast mode), else the
/// name in small letters.
#[must_use]
pub fn tier_name(tier: Option<&str>) -> Option<String> {
    let tier = tier?.trim().to_ascii_lowercase();
    if tier.is_empty() || STANDARD_TIERS.contains(&tier.as_str()) {
        None
    } else if tier == "priority" {
        Some("fast".to_owned())
    } else {
        Some(tier)
    }
}

/// The model as a "not priced yet" list names it: with the service tier
/// when it is not the standard one, such as `gpt-6.2-sol (service tier
/// 8h)`, so the reader sees which tier's rows are missing and not only the
/// model, whose standard rows may well be there.
#[must_use]
pub fn not_priced_name(model: &ModelRef, tier: Option<&str>) -> ModelRef {
    match tier_name(tier) {
        Some(tier) => ModelRef {
            provider: model.provider.clone(),
            model: format!("{} (service tier {tier})", model.model),
        },
        None => model.clone(),
    }
}

/// The names a model's rows go by in a region and a service tier, most
/// specific first: the region's names ([`regional_names`]), each with the
/// tier in front when the tier is not a standard one (`batch/us/<model>`,
/// `batch/<model>`). A tier never falls back to the standard price: a
/// message of a tier the table has no row for is not priced yet, never
/// priced as standard.
#[must_use]
pub fn priced_names(model: &str, region: Option<&str>, tier: Option<&str>) -> Vec<String> {
    let regional = regional_names(model, region);
    match tier_name(tier) {
        Some(tier) => regional
            .into_iter()
            .map(|name| format!("{tier}/{name}"))
            .collect(),
        None => regional,
    }
}

/// The name a region's rows give the regions they stand for when a cloud
/// charges one price in all of them, such as Vertex's regional endpoints.
pub const ANY_REGION: &str = "regional";

/// The region whose prices are the model's own: the rows without a region
/// in front.
pub const GLOBAL_REGION: &str = "global";

/// The names a model's rows go by in a region, most specific first: the
/// region in front (`eu/gpt-5.1`, `eu-central-1/anthropic.claude-v2:1`),
/// then [`ANY_REGION`] in front for every region but [`GLOBAL_REGION`]
/// (`regional/claude-sonnet-4-5@20250929`), then the model itself. A row
/// under a more specific name wins over one under a less specific name
/// from the same source, so a region falls back to the global price only
/// where the table has no row for it.
#[must_use]
pub fn regional_names(model: &str, region: Option<&str>) -> Vec<String> {
    let region = region
        .map(|region| region.trim().to_ascii_lowercase())
        .filter(|region| !region.is_empty() && region != GLOBAL_REGION);
    match region {
        Some(region) => vec![
            format!("{region}/{model}"),
            format!("{ANY_REGION}/{model}"),
            model.to_owned(),
        ],
        None => vec![model.to_owned()],
    }
}

/// What a long prompt's rows have in front of the model's names: a model
/// that costs more for a prompt over 100,000 tokens has its higher prices
/// under `above_100k/<name>` (ADR 0037).
pub const LONG_PROMPT_PREFIX: &str = "above_";

/// The prompt size and the name under it of a long prompt's row name:
/// `above_100k/batch/claude-haiku-5-5` is `(100_000,
/// "batch/claude-haiku-5-5")`. `None` for any other name.
#[must_use]
pub fn long_prompt_name(name: &str) -> Option<(u64, &str)> {
    let (threshold, model) = name.strip_prefix(LONG_PROMPT_PREFIX)?.split_once('/')?;
    let thousands = threshold.strip_suffix('k')?;
    if model.is_empty() || !thousands.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let tokens = thousands.parse::<u64>().ok()?.checked_mul(1_000)?;
    Some((tokens, model))
}

/// Why a message has no cost figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostLabel {
    /// Priced from the table: the figure stands.
    Priced,
    /// The message has no token counts. No cost, never zero.
    CountError,
    /// The table cannot price the message yet: it has no row for the model
    /// under the message's provider, or the provider is unknown and the
    /// providers in the table charge differently. Its own line on every
    /// report with its token counts, never zero.
    NotPricedYet,
}

impl CostLabel {
    /// The label as reports write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Priced => "priced",
            Self::CountError => "count error",
            Self::NotPricedYet => "not priced yet",
        }
    }
}

/// What one message cost, or why it has no figure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageCost {
    /// The cost, where the label is `Priced`.
    pub amount: Option<Money>,
    pub label: CostLabel,
    /// Kinds with tokens and no price, left out of the amount.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unpriced_kinds: BTreeSet<TokenKind>,
}

impl MessageCost {
    const fn without(label: CostLabel) -> Self {
        Self {
            amount: None,
            label,
            unpriced_kinds: BTreeSet::new(),
        }
    }

    /// The amount to add up: the cost, or zero in `currency` where the
    /// message has no figure. The label says which.
    #[must_use]
    pub fn amount_or_zero(&self, currency: Currency) -> Money {
        self.amount.unwrap_or_else(|| Money::zero(currency))
    }
}

/// The price table in force: every live row, in one currency. Rows are
/// found by model, as the managed table holds thousands of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TableRows")]
pub struct PriceTable {
    currency: Currency,
    rows: Vec<PriceRow>,
    /// The positions in `rows` of each model's rows.
    #[serde(skip)]
    by_model: BTreeMap<String, Vec<usize>>,
    /// The long prompt names of each name the table has them for: under
    /// `claude-haiku-5-5`, the threshold 100,000 and `above_100k/`.
    #[serde(skip)]
    long_prompts: BTreeMap<String, BTreeMap<Reverse<u64>, String>>,
}

/// A table as it is written down: the index is built again on reading.
#[derive(Deserialize)]
struct TableRows {
    currency: Currency,
    rows: Vec<PriceRow>,
}

impl From<TableRows> for PriceTable {
    fn from(table: TableRows) -> Self {
        let mut read = Self::new(table.currency);
        for (index, row) in table.rows.iter().enumerate() {
            read.index(&row.model, index);
        }
        read.rows = table.rows;
        read
    }
}

impl PriceTable {
    /// An empty table in a currency. The open edition ships without prices.
    #[must_use]
    pub const fn new(currency: Currency) -> Self {
        Self {
            currency,
            rows: Vec::new(),
            by_model: BTreeMap::new(),
            long_prompts: BTreeMap::new(),
        }
    }

    /// Finds the row at `index` by its model name from now on.
    fn index(&mut self, model: &str, index: usize) {
        self.by_model
            .entry(model.to_owned())
            .or_default()
            .push(index);
        if let Some((threshold, under)) = long_prompt_name(model)
            && let Some(prefix) = model.strip_suffix(under)
        {
            self.long_prompts
                .entry(under.to_owned())
                .or_default()
                .insert(Reverse(threshold), prefix.to_owned());
        }
    }

    #[must_use]
    pub const fn currency(&self) -> Currency {
        self.currency
    }

    /// Adds a row.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] if the price is not in the table's
    /// currency.
    pub fn insert(&mut self, row: PriceRow) -> Result<(), MoneyError> {
        if row.per_million.currency() != self.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: row.per_million.currency(),
            });
        }
        self.index(&row.model, self.rows.len());
        self.rows.push(row);
        Ok(())
    }

    /// Every row, in the order added.
    pub fn rows(&self) -> impl Iterator<Item = &PriceRow> {
        self.rows.iter()
    }

    /// The rows of one model, under every provider.
    fn of_model(&self, model: &str) -> impl Iterator<Item = &PriceRow> {
        self.by_model
            .get(model)
            .into_iter()
            .flatten()
            .filter_map(|index| self.rows.get(*index))
    }

    /// Whether the table holds this very row.
    #[must_use]
    pub fn contains(&self, row: &PriceRow) -> bool {
        self.of_model(&row.model).any(|live| live == row)
    }

    /// Whether the table has any row for a model of a provider valid on a
    /// date.
    #[must_use]
    pub fn knows(&self, provider: &str, model: &str, on: Date) -> bool {
        self.of_model(model)
            .any(|row| row.provider == provider && row.model == model && row.valid_from <= on)
    }

    /// The providers with a row for a model valid on a date, not counting
    /// the rows of a contract.
    #[must_use]
    pub fn providers_of(&self, model: &str, on: Date) -> BTreeSet<&str> {
        self.of_model(model)
            .filter(|row| {
                row.model == model
                    && row.valid_from <= on
                    && row.contract.is_none()
                    && row.attribute.is_none()
            })
            .map(|row| row.provider.as_str())
            .collect()
    }

    /// The names a call's rows go by when its prompt has `prompt` tokens:
    /// for every threshold under it that the table has rows for, the names
    /// with the threshold in front (`above_100k/batch/<model>`), highest
    /// threshold first, then `names` themselves. A kind a long prompt's
    /// rows leave out takes the price of the names under it.
    fn by_prompt(&self, names: Vec<String>, prompt: u64) -> Vec<String> {
        let prefixes: BTreeMap<&Reverse<u64>, &str> = names
            .iter()
            .filter_map(|name| self.long_prompts.get(name))
            .flatten()
            .filter(|(Reverse(threshold), _)| *threshold < prompt)
            .map(|(threshold, prefix)| (threshold, prefix.as_str()))
            .collect();
        let mut long_first: Vec<String> = prefixes
            .values()
            .flat_map(|prefix| names.iter().map(move |name| format!("{prefix}{name}")))
            .collect();
        long_first.extend(names);
        long_first
    }

    /// `p(c, provider, model, kind, as of date)`: among the rows valid on
    /// the date, the contract's own row if it has one, else the
    /// organization's, else the managed one; among those, the one valid
    /// from the latest date. A kind with no row of its own takes the price
    /// of the kind it is priced as ([`TokenKind::priced_as`]). `None` if no
    /// row is valid on the date.
    #[must_use]
    pub fn price(
        &self,
        provider: &str,
        model: &str,
        kind: &TokenKind,
        on: Date,
        contract: Option<&TagValue>,
    ) -> Option<Money> {
        self.price_for(provider, model, kind, on, contract, &Tags::new())
    }

    /// [`price`](Self::price) for a person whose tags on the day are
    /// `person`: rows limited to an attribute value count only when the
    /// person holds it. Among the rows that count, one entered by hand wins
    /// over an imported one, which wins over a managed one; then a
    /// contract's row, then an attribute's row, then the latest valid-from
    /// date (ADR 0031).
    #[must_use]
    pub fn price_for(
        &self,
        provider: &str,
        model: &str,
        kind: &TokenKind,
        on: Date,
        contract: Option<&TagValue>,
        person: &Tags,
    ) -> Option<Money> {
        self.price_named(provider, &[model], kind, on, contract, person)
    }

    /// [`price_for`](Self::price_for) over the names a model's rows go by
    /// in a region, most specific first ([`regional_names`]). The source
    /// decides first, then the contract and the attribute, then the more
    /// specific name, then the latest valid-from date: a row entered by
    /// hand for the model wins over a managed row for its region.
    fn price_named(
        &self,
        provider: &str,
        names: &[&str],
        kind: &TokenKind,
        on: Date,
        contract: Option<&TagValue>,
        person: &Tags,
    ) -> Option<Money> {
        self.own_price(provider, names, kind, on, contract, person)
            .or_else(|| {
                kind.priced_as()
                    .and_then(|alias| self.own_price(provider, names, &alias, on, contract, person))
            })
    }

    fn own_price(
        &self,
        provider: &str,
        names: &[&str],
        kind: &TokenKind,
        on: Date,
        contract: Option<&TagValue>,
        person: &Tags,
    ) -> Option<Money> {
        names
            .iter()
            .enumerate()
            .flat_map(|(rank, model)| {
                self.of_model(model)
                    .filter(move |row| {
                        row.provider == provider
                            && row.model == *model
                            && row.kind == *kind
                            && row.valid_from <= on
                            && row
                                .contract
                                .as_ref()
                                .is_none_or(|own| Some(own) == contract)
                            && row
                                .attribute
                                .as_ref()
                                .is_none_or(|attribute| attribute.held_in(person))
                    })
                    .map(move |row| (rank, row))
            })
            .max_by_key(|(rank, row)| {
                (
                    row.source,
                    row.contract.is_some(),
                    row.attribute.is_some(),
                    Reverse(*rank),
                    row.valid_from,
                )
            })
            .map(|(_, row)| row.per_million)
    }

    /// `C(e)` of a message as it was sent, under no contract.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if the amount does not fit.
    pub fn cost(&self, message: &Message) -> Result<MessageCost, MoneyError> {
        self.cost_for(
            message.tokens.as_ref(),
            Priced::model(message.model.provider.as_deref(), &message.model.model)
                .in_region(message.region())
                .in_tier(message.service_tier()),
            message.at,
            None,
            &Tags::new(),
        )
    }

    /// `C(e)`: what counts of a model cost at the prices in force at a
    /// moment, under a provider and a contract when known, or why they have
    /// no figure.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if the amount does not fit.
    pub fn cost_of(
        &self,
        tokens: Option<&TokenCounts>,
        provider: Option<&str>,
        model: &str,
        at: OffsetDateTime,
        contract: Option<&TagValue>,
    ) -> Result<MessageCost, MoneyError> {
        self.cost_for(
            tokens,
            Priced::model(provider, model),
            at,
            contract,
            &Tags::new(),
        )
    }

    /// [`cost_of`](Self::cost_of) for a model in a region, if the message
    /// says one, and a person whose tags on the message's day are
    /// `person`, so rows limited to an attribute value they hold count
    /// (ADR 0031). Each kind takes the row of the region where the table
    /// has one, else the model's own row ([`regional_names`]).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if the amount does not fit.
    pub fn cost_for(
        &self,
        tokens: Option<&TokenCounts>,
        model: Priced<'_>,
        at: OffsetDateTime,
        contract: Option<&TagValue>,
        person: &Tags,
    ) -> Result<MessageCost, MoneyError> {
        let Some(tokens) = tokens else {
            return Ok(MessageCost::without(CostLabel::CountError));
        };
        let on = date_of(at);
        let regional = self.by_prompt(
            priced_names(model.model, model.region, model.tier),
            tokens.prompt(),
        );
        let names: Vec<&str> = regional.iter().map(String::as_str).collect();
        let providers: Vec<&str> = match model.provider {
            Some(provider) if names.iter().any(|name| self.knows(provider, name, on)) => {
                vec![provider]
            }
            Some(_) => Vec::new(),
            None => names
                .iter()
                .flat_map(|name| self.providers_of(name, on))
                .collect::<BTreeSet<&str>>()
                .into_iter()
                .collect(),
        };
        if providers.is_empty() {
            return Ok(MessageCost::without(CostLabel::NotPricedYet));
        }
        let mut scaled = 0_i128;
        let mut priced_any = false;
        let mut unpriced_kinds = BTreeSet::new();
        for (kind, count) in tokens.summed() {
            let mut prices = providers
                .iter()
                .map(|provider| self.price_named(provider, &names, kind, on, contract, person));
            let Some(price) = prices.next() else {
                return Ok(MessageCost::without(CostLabel::NotPricedYet));
            };
            if prices.any(|other| other != price) {
                return Ok(MessageCost::without(CostLabel::NotPricedYet));
            }
            let Some(price) = price else {
                unpriced_kinds.insert(kind.clone());
                continue;
            };
            priced_any = true;
            let part = i128::from(count)
                .checked_mul(i128::from(price.nanos()))
                .ok_or(MoneyError::Overflow)?;
            scaled = scaled.checked_add(part).ok_or(MoneyError::Overflow)?;
        }
        if !priced_any && !unpriced_kinds.is_empty() {
            return Ok(MessageCost::without(CostLabel::NotPricedYet));
        }
        Ok(MessageCost {
            amount: Some(per_million(scaled, self.currency)?),
            label: CostLabel::Priced,
            unpriced_kinds,
        })
    }

    /// The prices of every kind a model has a row for on a date, under a
    /// provider, by kind.
    #[must_use]
    pub fn prices(&self, model: &ModelRef, on: Date) -> BTreeMap<TokenKind, Money> {
        let Some(provider) = model.provider.as_deref() else {
            return BTreeMap::new();
        };
        let kinds: BTreeSet<&TokenKind> = self
            .rows
            .iter()
            .filter(|row| row.provider == provider)
            .map(|row| &row.kind)
            .collect();
        kinds
            .into_iter()
            .filter_map(|kind| {
                self.price(provider, &model.model, kind, on, None)
                    .map(|price| (kind.clone(), price))
            })
            .collect()
    }
}

/// The date of a moment in UTC.
#[must_use]
pub fn date_of(moment: OffsetDateTime) -> Date {
    moment.to_offset(time::UtcOffset::UTC).date()
}

/// A sum of tokens times prices per million, rounded half away from zero
/// to the nano-unit once for the whole message.
fn per_million(scaled: i128, currency: Currency) -> Result<Money, MoneyError> {
    let whole = scaled
        .checked_div(TOKENS_PER_PRICE)
        .ok_or(MoneyError::Overflow)?;
    let rest = scaled
        .checked_rem(TOKENS_PER_PRICE)
        .ok_or(MoneyError::Overflow)?;
    let rounded = if rest
        .unsigned_abs()
        .checked_mul(2)
        .ok_or(MoneyError::Overflow)?
        < TOKENS_PER_PRICE.unsigned_abs()
    {
        whole
    } else if scaled.is_negative() {
        whole.checked_sub(1).ok_or(MoneyError::Overflow)?
    } else {
        whole.checked_add(1).ok_or(MoneyError::Overflow)?
    };
    i64::try_from(rounded)
        .map(|nanos| Money::from_nanos(nanos, currency))
        .map_err(|_| MoneyError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{MessageId, SessionFacts, SessionId, Signals};
    use crate::tags::Tags;
    use time::macros::{date, datetime};

    fn usd(text: &str) -> Money {
        Money::parse(text, Currency::USD).unwrap()
    }

    const SONNET: &str = "claude-sonnet-4-5";

    fn sonnet() -> ModelRef {
        ModelRef::new("anthropic", SONNET)
    }

    fn row(kind: TokenKind, price: &str, from: Date, source: PriceSource) -> PriceRow {
        PriceRow {
            provider: "anthropic".to_owned(),
            model: SONNET.to_owned(),
            kind,
            per_million: usd(price),
            valid_from: from,
            source,
            contract: None,
            attribute: None,
        }
    }

    fn table() -> PriceTable {
        let mut table = PriceTable::new(Currency::USD);
        let from = date!(2026 - 01 - 01);
        for (kind, price) in [
            (TokenKind::INPUT, "3"),
            (TokenKind::OUTPUT, "15"),
            (TokenKind::CACHE_WRITE, "3.75"),
            (TokenKind::CACHE_READ, "0.30"),
        ] {
            table
                .insert(row(kind, price, from, PriceSource::Managed))
                .unwrap();
        }
        table
    }

    fn message(tokens: Option<TokenCounts>, at: OffsetDateTime) -> Message {
        Message {
            session_id: SessionId::new("s1").unwrap(),
            message_id: MessageId::new("m1").unwrap(),
            person: TagValue::new("mara").unwrap(),
            model: sonnet(),
            tokens,
            at,
            agent_harness: "claude-code".to_owned(),
            agent_name: None,
            reported_cost: None,
            tags: Tags::new(),
            signals: Signals::default(),
            session: SessionFacts::default(),
            received: None,
        }
    }

    fn input(count: u64) -> TokenCounts {
        TokenCounts::new().with(TokenKind::INPUT, count)
    }

    const MARCH: OffsetDateTime = datetime!(2026-03-10 12:00 UTC);
    const ON: Date = date!(2026 - 03 - 10);

    fn team(key: &str) -> Tags {
        let mut tags = Tags::new();
        tags.insert(TagName::new("team").unwrap(), TagValue::new(key).unwrap());
        tags
    }

    fn scoped(price: &str, source: PriceSource, team_key: Option<&str>) -> PriceRow {
        PriceRow {
            contract: Some(TagValue::new("claude-enterprise").unwrap()),
            attribute: team_key.map(|key| PriceAttribute {
                name: TagName::new("team").unwrap(),
                key: TagValue::new(key).unwrap(),
            }),
            ..row(TokenKind::INPUT, price, date!(2026 - 02 - 01), source)
        }
    }

    #[test]
    fn a_row_for_an_attribute_value_counts_only_for_people_who_hold_it() {
        let mut table = table();
        table
            .insert(scoped("2.40", PriceSource::Imported, Some("platform")))
            .unwrap();
        let contract = TagValue::new("claude-enterprise").unwrap();
        let price = |person: &Tags| {
            table.price_for(
                "anthropic",
                SONNET,
                &TokenKind::INPUT,
                ON,
                Some(&contract),
                person,
            )
        };
        assert_eq!(price(&team("platform")), Some(usd("2.40")));
        assert_eq!(price(&team("web")), Some(usd("3")));
        assert_eq!(price(&Tags::new()), Some(usd("3")));
        let cost = table
            .cost_for(
                Some(&input(1_000_000)),
                Priced::model(Some("anthropic"), SONNET),
                MARCH,
                Some(&contract),
                &team("platform"),
            )
            .unwrap();
        assert_eq!(cost.amount, Some(usd("2.40")));
        assert_eq!(
            table
                .providers_of(SONNET, ON)
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["anthropic"]
        );
    }

    #[test]
    fn a_region_gives_its_own_names_first_and_global_gives_none() {
        assert_eq!(regional_names(SONNET, None), vec![SONNET.to_owned()]);
        assert_eq!(regional_names(SONNET, Some("")), vec![SONNET.to_owned()]);
        assert_eq!(
            regional_names(SONNET, Some(" Global ")),
            vec![SONNET.to_owned()]
        );
        assert_eq!(
            regional_names(SONNET, Some(" EU ")),
            vec![
                format!("eu/{SONNET}"),
                format!("regional/{SONNET}"),
                SONNET.to_owned()
            ]
        );
        let priced = Priced::model(Some("anthropic"), SONNET);
        assert_eq!(priced.region, None);
        assert_eq!(priced.in_region(Some("eu")).region, Some("eu"));
        assert_eq!(priced.in_region(Some("eu")).model, SONNET);
    }

    fn named(model: &str, kind: TokenKind, price: &str, source: PriceSource) -> PriceRow {
        PriceRow {
            model: model.to_owned(),
            ..row(kind, price, date!(2026 - 01 - 01), source)
        }
    }

    fn in_region(region: Option<&str>, tokens: TokenCounts) -> Result<MessageCost, MoneyError> {
        let mut sent = message(Some(tokens), MARCH);
        if let Some(region) = region {
            sent.signals
                .resource
                .insert(crate::message::REGION_SIGNAL.to_owned(), region.to_owned());
        }
        table_with_regions().cost(&sent)
    }

    /// Sonnet at 3 for input and 15 for output everywhere, 3.3 for input in
    /// any region but global, 3.6 for input in `us-gov-east-1`.
    fn table_with_regions() -> PriceTable {
        let mut table = table();
        for row in [
            named(
                &format!("regional/{SONNET}"),
                TokenKind::INPUT,
                "3.3",
                PriceSource::Managed,
            ),
            named(
                &format!("us-gov-east-1/{SONNET}"),
                TokenKind::INPUT,
                "3.6",
                PriceSource::Managed,
            ),
        ] {
            table.insert(row).unwrap();
        }
        table
    }

    #[test]
    fn a_regions_row_wins_and_a_kind_without_one_takes_the_models_row() {
        let tokens = input(1_000_000).with(TokenKind::OUTPUT, 1_000_000);
        assert_eq!(
            in_region(None, tokens.clone()).unwrap().amount,
            Some(usd("18"))
        );
        assert_eq!(
            in_region(Some("global"), tokens.clone()).unwrap().amount,
            Some(usd("18"))
        );
        // Input from the regional row, output from the model's own.
        assert_eq!(
            in_region(Some("europe-west1"), tokens.clone())
                .unwrap()
                .amount,
            Some(usd("18.3"))
        );
        // The region's own row wins over the regional one.
        assert_eq!(
            in_region(Some("us-gov-east-1"), tokens).unwrap().amount,
            Some(usd("18.6"))
        );
    }

    #[test]
    fn a_tier_puts_its_name_in_front_and_a_standard_tier_puts_none() {
        assert_eq!(tier_name(None), None);
        for standard in [
            "",
            " ",
            "standard",
            "Default",
            "auto",
            "standard_only",
            "on_demand",
            "scale",
            "soonest",
        ] {
            assert_eq!(tier_name(Some(standard)), None, "{standard}");
        }
        assert_eq!(tier_name(Some("8H")), Some("8h".to_owned()));
        let sol = ModelRef::new("openai", "gpt-6.2-sol");
        assert_eq!(not_priced_name(&sol, None), sol);
        assert_eq!(not_priced_name(&sol, Some("default")), sol);
        assert_eq!(
            not_priced_name(&sol, Some("8h")).to_string(),
            "openai/gpt-6.2-sol (service tier 8h)"
        );
        assert_eq!(tier_name(Some(" Batch ")), Some("batch".to_owned()));
        assert_eq!(tier_name(Some("priority")), Some("fast".to_owned()));
        assert_eq!(tier_name(Some("ultrafast")), Some("ultrafast".to_owned()));
        assert_eq!(priced_names(SONNET, None, None), vec![SONNET.to_owned()]);
        assert_eq!(
            priced_names(SONNET, None, Some("standard")),
            vec![SONNET.to_owned()]
        );
        assert_eq!(
            priced_names(SONNET, Some("us"), Some("batch")),
            vec![
                format!("batch/us/{SONNET}"),
                format!("batch/regional/{SONNET}"),
                format!("batch/{SONNET}")
            ]
        );
        let priced = Priced::model(Some("anthropic"), SONNET);
        assert_eq!(priced.tier, None);
        assert_eq!(priced.in_tier(Some("batch")).tier, Some("batch"));
        assert_eq!(priced.in_tier(Some("batch")).model, SONNET);
    }

    fn in_tier(
        tier: Option<&str>,
        region: Option<&str>,
        tokens: TokenCounts,
    ) -> Result<MessageCost, MoneyError> {
        let mut sent = message(Some(tokens), MARCH);
        if let Some(tier) = tier {
            sent.signals.other.insert(
                crate::message::SERVICE_TIER_SIGNAL.to_owned(),
                serde_json::Value::from(tier),
            );
        }
        if let Some(region) = region {
            sent.signals
                .resource
                .insert(crate::message::REGION_SIGNAL.to_owned(), region.to_owned());
        }
        let mut table = table_with_regions();
        for row in [
            named(
                &format!("batch/{SONNET}"),
                TokenKind::INPUT,
                "1.5",
                PriceSource::Managed,
            ),
            named(
                &format!("batch/{SONNET}"),
                TokenKind::OUTPUT,
                "7.5",
                PriceSource::Managed,
            ),
            named(
                &format!("batch/us/{SONNET}"),
                TokenKind::INPUT,
                "1.65",
                PriceSource::Managed,
            ),
        ] {
            table.insert(row).unwrap();
        }
        table.cost(&sent)
    }

    #[test]
    fn a_tier_is_priced_at_its_own_rows_and_never_at_the_standard_ones() {
        let tokens = input(1_000_000).with(TokenKind::OUTPUT, 1_000_000);
        assert_eq!(
            in_tier(None, None, tokens.clone()).unwrap().amount,
            Some(usd("18"))
        );
        assert_eq!(
            in_tier(Some("standard"), None, tokens.clone())
                .unwrap()
                .amount,
            Some(usd("18"))
        );
        assert_eq!(
            in_tier(Some("batch"), None, tokens.clone()).unwrap().amount,
            Some(usd("9"))
        );
        // The tier's row for the region wins; output takes the tier's own.
        assert_eq!(
            in_tier(Some("batch"), Some("us"), tokens.clone())
                .unwrap()
                .amount,
            Some(usd("9.15"))
        );
        // A tier the table has no row for is not priced yet, never the
        // standard price.
        let flex = in_tier(Some("flex"), None, tokens.clone()).unwrap();
        assert_eq!(flex.label, CostLabel::NotPricedYet);
        assert_eq!(flex.amount, None);
        // A kind the tier has no row for is listed, the rest priced.
        let cached = in_tier(
            Some("batch"),
            None,
            tokens.with(TokenKind::CACHE_READ, 1_000_000),
        )
        .unwrap();
        assert_eq!(cached.amount, Some(usd("9")));
        assert!(cached.unpriced_kinds.contains(&TokenKind::CACHE_READ));
    }

    #[test]
    fn a_long_prompt_name_says_its_threshold_and_the_name_under_it() {
        assert_eq!(
            long_prompt_name("above_100k/claude-haiku-5-5"),
            Some((100_000, "claude-haiku-5-5"))
        );
        assert_eq!(
            long_prompt_name("above_272k/batch/us/gpt-6"),
            Some((272_000, "batch/us/gpt-6"))
        );
        assert_eq!(long_prompt_name("above_0k/m"), Some((0, "m")));
        for not_long in [
            "claude-haiku-5-5",
            "batch/above_100k/m",
            "above_100k",
            "above_100k/",
            "above_k/m",
            "above_100/m",
            "above_+100k/m",
            "above_1x0k/m",
            "above_99999999999999999999k/m",
            "below_100k/m",
        ] {
            assert_eq!(long_prompt_name(not_long), None, "{not_long}");
        }
    }

    const HAIKU: &str = "claude-haiku-5-5";

    /// Haiku 5.5 as Anthropic prices it: 0.10 and 0.50 per million, and
    /// 0.50 and 2.50 for a prompt over 100,000 tokens; the Batch API half
    /// of each; no long prompt row for cache writes.
    fn haiku_table() -> PriceTable {
        let mut table = PriceTable::new(Currency::USD);
        for (model, kind, price) in [
            (HAIKU, TokenKind::INPUT, "0.10"),
            (HAIKU, TokenKind::OUTPUT, "0.50"),
            (HAIKU, TokenKind::CACHE_READ, "0.01"),
            (HAIKU, TokenKind::CACHE_WRITE, "0.125"),
            ("above_100k/claude-haiku-5-5", TokenKind::INPUT, "0.50"),
            ("above_100k/claude-haiku-5-5", TokenKind::OUTPUT, "2.50"),
            ("above_100k/claude-haiku-5-5", TokenKind::CACHE_READ, "0.05"),
            ("batch/claude-haiku-5-5", TokenKind::INPUT, "0.05"),
            ("batch/claude-haiku-5-5", TokenKind::OUTPUT, "0.25"),
            (
                "above_100k/batch/claude-haiku-5-5",
                TokenKind::INPUT,
                "0.25",
            ),
            (
                "above_100k/batch/claude-haiku-5-5",
                TokenKind::OUTPUT,
                "1.25",
            ),
            ("above_100k/other-model", TokenKind::INPUT, "9"),
            ("above_50k/other-model", TokenKind::INPUT, "9"),
        ] {
            table
                .insert(named(model, kind, price, PriceSource::Managed))
                .unwrap();
        }
        table
    }

    fn haiku(table: &PriceTable, tier: Option<&str>, tokens: &TokenCounts) -> Option<Money> {
        table
            .cost_for(
                Some(tokens),
                Priced::model(Some("anthropic"), HAIKU).in_tier(tier),
                MARCH,
                None,
                &Tags::new(),
            )
            .unwrap()
            .amount
    }

    #[test]
    fn a_prompt_over_a_threshold_is_priced_at_the_long_prompt_rows() {
        let table = haiku_table();
        let cost = |tokens: TokenCounts| haiku(&table, None, &tokens);
        // 200k in and 20k out: 0.10 + 0.05, not 0.02 + 0.01.
        assert_eq!(
            cost(input(200_000).with(TokenKind::OUTPUT, 20_000)),
            Some(usd("0.15"))
        );
        // Cache reads count toward the threshold and pay the higher price.
        assert_eq!(
            cost(
                input(20_000)
                    .with(TokenKind::CACHE_READ, 100_000)
                    .with(TokenKind::OUTPUT, 10_000)
            ),
            Some(usd("0.04"))
        );
        // Exactly at the threshold is not over it.
        assert_eq!(cost(input(100_000)), Some(usd("0.01")));
        assert_eq!(cost(input(100_001)), Some(usd("0.0500005")));
        assert_eq!(
            cost(input(99_999).with(TokenKind::CACHE_WRITE, 1)),
            Some(usd("0.010000025"))
        );
        // Output does not count toward the threshold.
        assert_eq!(
            cost(input(1_000).with(TokenKind::OUTPUT, 200_000)),
            Some(usd("0.1001"))
        );
        // A kind without a long prompt row takes the model's own price.
        assert_eq!(
            cost(input(100_000).with(TokenKind::CACHE_WRITE, 100_000)),
            Some(usd("0.0625"))
        );
        // A tier's long prompt rows go under the tier's name.
        assert_eq!(
            haiku(
                &table,
                Some("batch"),
                &input(200_000).with(TokenKind::OUTPUT, 20_000)
            ),
            Some(usd("0.075"))
        );
        assert_eq!(
            haiku(&table, Some("batch"), &input(100_000)),
            Some(usd("0.005"))
        );
    }

    #[test]
    fn the_highest_threshold_under_the_prompt_wins() {
        let mut haikus = haiku_table();
        haikus
            .insert(named(
                "above_200k/claude-haiku-5-5",
                TokenKind::INPUT,
                "1",
                PriceSource::Managed,
            ))
            .unwrap();
        assert_eq!(haiku(&haikus, None, &input(250_000)), Some(usd("0.25")));
        assert_eq!(haiku(&haikus, None, &input(200_000)), Some(usd("0.1")));
        // Output has no 200k row and takes the 100k one.
        assert_eq!(
            haiku(
                &haikus,
                None,
                &input(250_000).with(TokenKind::OUTPUT, 100_000)
            ),
            Some(usd("0.5"))
        );
        // A model with no long prompt rows is priced as before.
        let mut plain = table();
        plain
            .insert(named(
                "above_100k/claude-haiku-5-5",
                TokenKind::INPUT,
                "9",
                PriceSource::Managed,
            ))
            .unwrap();
        let sonnet = plain
            .cost_of(
                Some(&input(1_000_000)),
                Some("anthropic"),
                SONNET,
                MARCH,
                None,
            )
            .unwrap();
        assert_eq!(sonnet.amount, Some(usd("3")));
    }

    #[test]
    fn a_row_entered_by_hand_for_the_model_wins_over_a_managed_row_for_its_region() {
        let mut table = table_with_regions();
        let eu = Some("europe-west1");
        let price = |table: &PriceTable| {
            table.price_named(
                "anthropic",
                &[&format!("regional/{SONNET}"), SONNET],
                &TokenKind::INPUT,
                ON,
                None,
                &Tags::new(),
            )
        };
        assert_eq!(price(&table), Some(usd("3.3")));
        assert_eq!(regional_names(SONNET, eu).len(), 3);
        table
            .insert(named(
                SONNET,
                TokenKind::INPUT,
                "2",
                PriceSource::Organization,
            ))
            .unwrap();
        assert_eq!(price(&table), Some(usd("2")));
        // A row entered by hand for the region wins over that.
        table
            .insert(named(
                &format!("regional/{SONNET}"),
                TokenKind::INPUT,
                "2.2",
                PriceSource::Organization,
            ))
            .unwrap();
        assert_eq!(price(&table), Some(usd("2.2")));
    }

    #[test]
    fn a_model_known_only_in_a_region_is_priced_there_and_nowhere_else() {
        let mut table = PriceTable::new(Currency::USD);
        table
            .insert(named(
                "eu/gpt-5.1",
                TokenKind::INPUT,
                "1.375",
                PriceSource::Managed,
            ))
            .unwrap();
        let cost = |provider: Option<&str>, region: Option<&str>| {
            table
                .cost_for(
                    Some(&input(1_000_000)),
                    Priced::model(provider, "gpt-5.1").in_region(region),
                    MARCH,
                    None,
                    &Tags::new(),
                )
                .unwrap()
        };
        assert_eq!(
            cost(Some("anthropic"), Some("eu")).amount,
            Some(usd("1.375"))
        );
        assert_eq!(cost(None, Some("eu")).amount, Some(usd("1.375")));
        assert_eq!(cost(Some("anthropic"), None).label, CostLabel::NotPricedYet);
        assert_eq!(cost(None, None).label, CostLabel::NotPricedYet);
        assert_eq!(
            cost(Some("openai"), Some("eu")).label,
            CostLabel::NotPricedYet
        );
    }

    #[test]
    fn a_row_entered_by_hand_wins_over_an_imported_row_and_imported_over_managed() {
        let contract = TagValue::new("claude-enterprise").unwrap();
        let mut table = table();
        table
            .insert(scoped("2.55", PriceSource::Imported, None))
            .unwrap();
        table
            .insert(scoped("2.40", PriceSource::Imported, Some("platform")))
            .unwrap();
        let price = |table: &PriceTable, person: &Tags| {
            table.price_for(
                "anthropic",
                SONNET,
                &TokenKind::INPUT,
                ON,
                Some(&contract),
                person,
            )
        };
        assert_eq!(price(&table, &team("web")), Some(usd("2.55")));
        assert_eq!(price(&table, &team("platform")), Some(usd("2.40")));
        // A row for every contract typed in by hand, even an older one,
        // wins over both imported rows.
        table
            .insert(row(
                TokenKind::INPUT,
                "2.00",
                date!(2026 - 01 - 15),
                PriceSource::Organization,
            ))
            .unwrap();
        assert_eq!(price(&table, &team("platform")), Some(usd("2.00")));
        assert_eq!(price(&table, &team("web")), Some(usd("2.00")));
    }

    #[test]
    fn rows_without_an_attribute_read_as_before() {
        let text = serde_json::to_value(row(
            TokenKind::INPUT,
            "3",
            date!(2026 - 01 - 01),
            PriceSource::Imported,
        ))
        .unwrap();
        assert!(text.get("attribute").is_none());
        assert_eq!(text["source"], "imported");
        let read: PriceRow = serde_json::from_value(serde_json::json!({
            "provider": "anthropic", "model": SONNET, "kind": "input",
            "per_million": {"nanos": 3_000_000_000_i64, "currency": "USD"},
            "valid_from": "2026-01-01"
        }))
        .unwrap();
        assert_eq!(read.attribute, None);
        assert_eq!(read.source, PriceSource::Managed);
    }

    #[test]
    fn cost_is_tokens_times_the_price_per_million() {
        let tokens = TokenCounts::new()
            .with(TokenKind::INPUT, 1_000_000)
            .with(TokenKind::OUTPUT, 100_000)
            .with(TokenKind::CACHE_WRITE, 10_000)
            .with(TokenKind::CACHE_READ, 1_000);
        // 3 + 1.5 + 0.0375 + 0.0003
        let cost = table().cost(&message(Some(tokens), MARCH)).unwrap();
        assert_eq!(cost.amount, Some(usd("4.5378")));
        assert_eq!(cost.label, CostLabel::Priced);
        assert!(cost.unpriced_kinds.is_empty());
        assert_eq!(cost.amount_or_zero(Currency::USD), usd("4.5378"));
    }

    #[test]
    fn a_message_without_counts_is_a_count_error_not_zero() {
        let cost = table().cost(&message(None, MARCH)).unwrap();
        assert_eq!(cost.amount, None);
        assert_eq!(cost.label, CostLabel::CountError);
        assert_eq!(cost.amount_or_zero(Currency::USD), usd("0"));
        // Zero counts are counts: the cost is zero and priced.
        let zero = table()
            .cost(&message(Some(TokenCounts::new()), MARCH))
            .unwrap();
        assert_eq!(zero.amount, Some(usd("0")));
        assert_eq!(zero.label, CostLabel::Priced);
    }

    #[test]
    fn a_model_the_table_does_not_have_is_not_priced_yet() {
        let mut unknown = message(Some(input(1_000)), MARCH);
        unknown.model = ModelRef::new("acme", "mystery-1");
        let cost = table().cost(&unknown).unwrap();
        assert_eq!(cost.amount, None);
        assert_eq!(cost.label, CostLabel::NotPricedYet);
        assert_eq!(cost.label.as_str(), "not priced yet");
        assert!(table().knows("anthropic", SONNET, ON));
        assert!(!table().knows("anthropic", SONNET, date!(2025 - 12 - 31)));
        assert!(!table().knows("anthropic", "mystery-1", ON));
        assert!(!table().knows("acme", SONNET, ON));
        // Zero counts of a model with no price row are not priced either.
        unknown.tokens = Some(TokenCounts::new());
        assert_eq!(
            table().cost(&unknown).unwrap().label,
            CostLabel::NotPricedYet
        );
        assert_eq!(CostLabel::Priced.as_str(), "priced");
        assert_eq!(CostLabel::CountError.as_str(), "count error");
    }

    #[test]
    fn a_kind_without_a_price_is_listed_and_the_rest_is_priced() {
        let mut table = PriceTable::new(Currency::USD);
        table
            .insert(row(
                TokenKind::INPUT,
                "3",
                date!(2026 - 01 - 01),
                PriceSource::Managed,
            ))
            .unwrap();
        let input_only = message(Some(input(1_000_000)), MARCH);
        let cost = table.cost(&input_only).unwrap();
        assert_eq!(cost.amount, Some(usd("3")));
        assert!(cost.unpriced_kinds.is_empty());
        let reasoning = TokenKind::new("reasoning").unwrap();
        let with_more = message(
            Some(
                input(1_000_000)
                    .with(TokenKind::OUTPUT, 1)
                    .with(reasoning.clone(), 5),
            ),
            MARCH,
        );
        let cost = table.cost(&with_more).unwrap();
        assert_eq!(cost.label, CostLabel::Priced);
        assert_eq!(cost.amount, Some(usd("3")));
        assert_eq!(
            cost.unpriced_kinds,
            [TokenKind::OUTPUT, reasoning.clone()].into_iter().collect()
        );
        // Only unpriced kinds: nothing stands, so not priced yet, never zero.
        let only_unknown = message(Some(TokenCounts::new().with(reasoning, 5)), MARCH);
        let cost = table.cost(&only_unknown).unwrap();
        assert_eq!(cost.label, CostLabel::NotPricedYet);
        assert_eq!(cost.amount, None);
        assert!(cost.unpriced_kinds.is_empty());
    }

    #[test]
    fn a_plain_cache_write_is_priced_as_five_minutes_and_finer_counts_win() {
        let mut table = table();
        table
            .insert(row(
                TokenKind::CACHE_WRITE_1H,
                "6",
                date!(2026 - 01 - 01),
                PriceSource::Managed,
            ))
            .unwrap();
        // No cache_write_5m row: it takes the plain cache write's price.
        assert_eq!(
            table.price("anthropic", SONNET, &TokenKind::CACHE_WRITE_5M, ON, None),
            Some(usd("3.75"))
        );
        let plain = TokenCounts::new().with(TokenKind::CACHE_WRITE, 1_000_000);
        assert_eq!(
            table
                .cost(&message(Some(plain.clone()), MARCH))
                .unwrap()
                .amount,
            Some(usd("3.75"))
        );
        // The same call told finer: 600k at 3.75 and 400k at 6; the plain
        // count is not added again.
        let finer = plain
            .with(TokenKind::CACHE_WRITE_5M, 600_000)
            .with(TokenKind::CACHE_WRITE_1H, 400_000);
        assert_eq!(
            table.cost(&message(Some(finer), MARCH)).unwrap().amount,
            Some(usd("4.65"))
        );
        // A table that has only a 5-minute row prices a plain write with it.
        let mut five = PriceTable::new(Currency::USD);
        five.insert(row(
            TokenKind::CACHE_WRITE_5M,
            "4",
            date!(2026 - 01 - 01),
            PriceSource::Managed,
        ))
        .unwrap();
        assert_eq!(
            five.price("anthropic", SONNET, &TokenKind::CACHE_WRITE, ON, None),
            Some(usd("4"))
        );
        assert_eq!(
            five.price("anthropic", SONNET, &TokenKind::CACHE_WRITE_1H, ON, None),
            None
        );
    }

    #[test]
    fn without_a_provider_a_message_is_priced_only_when_every_provider_agrees() {
        let mut table = table();
        for (kind, price) in [(TokenKind::INPUT, "3"), (TokenKind::OUTPUT, "16")] {
            let mut bedrock = row(kind, price, date!(2026 - 01 - 01), PriceSource::Managed);
            bedrock.provider = "aws_bedrock".to_owned();
            table.insert(bedrock).unwrap();
        }
        assert_eq!(
            table
                .providers_of(SONNET, ON)
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["anthropic", "aws_bedrock"]
        );
        let mut unreported = message(Some(input(1_000_000)), MARCH);
        unreported.model = ModelRef::unreported(SONNET);
        // Both charge 3 for input.
        assert_eq!(table.cost(&unreported).unwrap().amount, Some(usd("3")));
        // They differ on output: 15 against 16.
        unreported.tokens = Some(input(1_000_000).with(TokenKind::OUTPUT, 1));
        assert_eq!(
            table.cost(&unreported).unwrap().label,
            CostLabel::NotPricedYet
        );
        // Bedrock has no cache read price, Anthropic has one: not the same.
        unreported.tokens = Some(TokenCounts::new().with(TokenKind::CACHE_READ, 1));
        assert_eq!(
            table.cost(&unreported).unwrap().label,
            CostLabel::NotPricedYet
        );
        // No provider in the table has the model.
        unreported.model = ModelRef::unreported("mystery-1");
        assert_eq!(
            table.cost(&unreported).unwrap().label,
            CostLabel::NotPricedYet
        );
        // A contract's own rows never make a provider count here.
        let mut contract_only = row(
            TokenKind::INPUT,
            "1",
            date!(2026 - 01 - 01),
            PriceSource::Organization,
        );
        contract_only.provider = "acme".to_owned();
        contract_only.contract = Some(TagValue::new("acme-deal").unwrap());
        table.insert(contract_only).unwrap();
        assert_eq!(table.providers_of(SONNET, ON).len(), 2);
    }

    #[test]
    fn the_contracts_own_price_wins_for_its_messages_only() {
        let mut table = table();
        let deal = TagValue::new("anthropic-api").unwrap();
        let mut own = row(
            TokenKind::INPUT,
            "2",
            date!(2026 - 02 - 01),
            PriceSource::Organization,
        );
        own.contract = Some(deal.clone());
        table.insert(own).unwrap();
        // An organization row valid later does not beat the contract's row.
        table
            .insert(row(
                TokenKind::INPUT,
                "2.5",
                date!(2026 - 03 - 01),
                PriceSource::Organization,
            ))
            .unwrap();
        assert_eq!(
            table.price("anthropic", SONNET, &TokenKind::INPUT, ON, Some(&deal)),
            Some(usd("2"))
        );
        assert_eq!(
            table.price("anthropic", SONNET, &TokenKind::INPUT, ON, None),
            Some(usd("2.5"))
        );
        let other = TagValue::new("claude-team").unwrap();
        assert_eq!(
            table.price("anthropic", SONNET, &TokenKind::INPUT, ON, Some(&other)),
            Some(usd("2.5"))
        );
        // Kinds the contract has no row for take the table's price.
        let cost = table
            .cost_of(
                Some(&input(1_000_000).with(TokenKind::OUTPUT, 1_000_000)),
                Some("anthropic"),
                SONNET,
                MARCH,
                Some(&deal),
            )
            .unwrap();
        assert_eq!(cost.amount, Some(usd("17")));
    }

    #[test]
    fn the_price_as_of_the_message_time_is_the_latest_valid_row() {
        let mut table = table();
        table
            .insert(row(
                TokenKind::INPUT,
                "6",
                date!(2026 - 03 - 15),
                PriceSource::Managed,
            ))
            .unwrap();
        let price = |on| table.price("anthropic", SONNET, &TokenKind::INPUT, on, None);
        assert_eq!(price(date!(2026 - 03 - 10)), Some(usd("3")));
        assert_eq!(price(date!(2026 - 03 - 15)), Some(usd("6")));
        assert_eq!(price(date!(2025 - 12 - 31)), None);
        let tokens = input(1_000_000);
        let before = table
            .cost(&message(
                Some(tokens.clone()),
                datetime!(2026-03-14 23:59 UTC),
            ))
            .unwrap();
        assert_eq!(before.amount, Some(usd("3")));
        let after = table
            .cost(&message(
                Some(tokens.clone()),
                datetime!(2026-03-15 00:00 UTC),
            ))
            .unwrap();
        assert_eq!(after.amount, Some(usd("6")));
        let too_early = table
            .cost(&message(Some(tokens), datetime!(2025-12-31 23:59 UTC)))
            .unwrap();
        assert_eq!(too_early.label, CostLabel::NotPricedYet);
    }

    #[test]
    fn the_organizations_override_wins_over_the_managed_row() {
        let mut table = table();
        table
            .insert(row(
                TokenKind::INPUT,
                "2",
                date!(2026 - 02 - 01),
                PriceSource::Organization,
            ))
            .unwrap();
        // A newer managed row does not beat an older override.
        table
            .insert(row(
                TokenKind::INPUT,
                "9",
                date!(2026 - 03 - 01),
                PriceSource::Managed,
            ))
            .unwrap();
        let price = |on| table.price("anthropic", SONNET, &TokenKind::INPUT, on, None);
        assert_eq!(price(date!(2026 - 03 - 10)), Some(usd("2")));
        // Before the override was valid, the managed row stands.
        assert_eq!(price(date!(2026 - 01 - 15)), Some(usd("3")));
        assert_eq!(table.prices(&sonnet(), ON).len(), 4);
        assert!(table.prices(&ModelRef::unreported(SONNET), ON).is_empty());
        assert_eq!(table.rows().count(), 6);
    }

    #[test]
    fn a_fraction_of_a_nano_unit_rounds_half_away_from_zero() {
        assert_eq!(per_million(500_000, Currency::USD).unwrap().nanos(), 1);
        assert_eq!(per_million(499_999, Currency::USD).unwrap().nanos(), 0);
        assert_eq!(per_million(-500_000, Currency::USD).unwrap().nanos(), -1);
        assert_eq!(per_million(-499_999, Currency::USD).unwrap().nanos(), 0);
        assert_eq!(per_million(2_500_000, Currency::USD).unwrap().nanos(), 3);
        assert_eq!(
            per_million(i128::MAX, Currency::USD),
            Err(MoneyError::Overflow)
        );
        let mut table = PriceTable::new(Currency::USD);
        table
            .insert(PriceRow {
                per_million: Money::from_nanos(i64::MAX, Currency::USD),
                ..row(
                    TokenKind::INPUT,
                    "0",
                    date!(2026 - 01 - 01),
                    PriceSource::Managed,
                )
            })
            .unwrap();
        assert_eq!(
            table.cost(&message(Some(input(u64::MAX)), MARCH)),
            Err(MoneyError::Overflow)
        );
    }

    #[test]
    fn prices_by_kind_list_only_the_kinds_with_a_row() {
        let mut table = PriceTable::new(Currency::USD);
        assert!(table.prices(&sonnet(), ON).is_empty());
        table
            .insert(row(
                TokenKind::OUTPUT,
                "15",
                date!(2026 - 01 - 01),
                PriceSource::Managed,
            ))
            .unwrap();
        let prices = table.prices(&sonnet(), ON);
        assert_eq!(prices.len(), 1);
        assert_eq!(prices.get(&TokenKind::OUTPUT), Some(&usd("15")));
        assert_eq!(prices.get(&TokenKind::INPUT), None);
        assert!(table.prices(&sonnet(), date!(2025 - 12 - 31)).is_empty());
        // A row of another model or another provider is not this model's.
        let mut other_model = row(
            TokenKind::INPUT,
            "3",
            date!(2026 - 01 - 01),
            PriceSource::Managed,
        );
        other_model.model = "claude-haiku-4-5".to_owned();
        table.insert(other_model).unwrap();
        let mut other_provider = row(
            TokenKind::CACHE_READ,
            "0.3",
            date!(2026 - 01 - 01),
            PriceSource::Managed,
        );
        other_provider.provider = "aws_bedrock".to_owned();
        table.insert(other_provider).unwrap();
        assert_eq!(table.prices(&sonnet(), ON).len(), 1);
    }

    #[test]
    fn rows_must_be_in_the_tables_currency() {
        let mut table = PriceTable::new(Currency::USD);
        let mut euro = row(
            TokenKind::INPUT,
            "3",
            date!(2026 - 01 - 01),
            PriceSource::Managed,
        );
        euro.per_million = Money::zero(Currency::EUR);
        assert!(matches!(
            table.insert(euro),
            Err(MoneyError::CurrencyMismatch { .. })
        ));
        assert_eq!(table.currency(), Currency::USD);
        assert_eq!(table.rows().count(), 0);
    }

    #[test]
    fn rows_read_from_json_as_managed_by_default() {
        let json = r#"{"provider": "anthropic", "model": "claude-sonnet-4-5", "kind": "input",
            "per_million": {"nanos": 3000000000, "currency": "USD"}, "valid_from": "2026-01-01"}"#;
        let row: PriceRow = serde_json::from_str(json).unwrap();
        assert_eq!(row.source, PriceSource::Managed);
        assert_eq!(row.contract, None);
        assert_eq!(row.model_ref(), sonnet());
        assert_eq!(row.valid_from, date!(2026 - 01 - 01));
        assert!(!serde_json::to_string(&row).unwrap().contains("contract"));
        let json = serde_json::to_string(&table()).unwrap();
        assert_eq!(serde_json::from_str::<PriceTable>(&json).unwrap(), table());
        assert_eq!(
            date_of(datetime!(2026-04-01 01:00 +02:00)),
            date!(2026 - 03 - 31)
        );
    }

    #[test]
    fn rows_are_found_by_model_also_after_reading_json() {
        let mut table = table();
        let mut other = row(
            TokenKind::INPUT,
            "1",
            date!(2026 - 01 - 01),
            PriceSource::Managed,
        );
        other.model = "claude-haiku-4-5".to_owned();
        table.insert(other.clone()).unwrap();
        let read: PriceTable =
            serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
        for table in [&table, &read] {
            assert!(table.contains(&other));
            let mut missing = other.clone();
            missing.per_million = usd("2");
            assert!(!table.contains(&missing));
            assert!(table.knows("anthropic", "claude-haiku-4-5", date!(2026 - 02 - 01)));
            assert!(!table.knows("openai", "claude-haiku-4-5", date!(2026 - 02 - 01)));
            assert_eq!(
                table.price(
                    "anthropic",
                    "claude-haiku-4-5",
                    &TokenKind::INPUT,
                    date!(2026 - 02 - 01),
                    None
                ),
                Some(usd("1"))
            );
            assert_eq!(
                table.price(
                    "anthropic",
                    SONNET,
                    &TokenKind::INPUT,
                    date!(2026 - 02 - 01),
                    None
                ),
                Some(usd("3"))
            );
            assert_eq!(
                table.providers_of("claude-haiku-4-5", date!(2026 - 02 - 01)),
                BTreeSet::from(["anthropic"])
            );
        }
    }
}
