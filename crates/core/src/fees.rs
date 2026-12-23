//! Fee shares: a flat contract's fee spread over the work it paid for
//! (ADR 0033).
//!
//! Each bill of a flat contract with a known fee is spread over the tag sets
//! of the messages under that contract in the bill's range, in proportion
//! to what each tag set's messages cost at the price table (ADR 0040): a
//! Copilot seat plan's fee stays on the people and teams who used Copilot.
//! A report by client then shows each client's share of the fee beside its
//! cost, and so does a report by project, person or any other name, from
//! the same parts. A contract may instead set fixed shares by hand on one
//! tag name. A plan with no priced messages of its own in the range, such
//! as idle seats or chat seats without fixed shares, leaves the fee in one
//! part with no tags but the contract: unassigned overhead. The parts of
//! one fee always add up to the fee.
//!
//! A metered contract's bill that gives a fee of its own, such as a cloud
//! bill's provisioned throughput (ADR 0032, ADR 0038), is spread the same
//! way (ADR 0043): over the messages under its contract in the bill's
//! range, else unassigned. A metered contract's terms never give a fee.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::Date;

use crate::bill::Bill;
use crate::contract::{ContractKind, ContractTerms, FeeShares};
use crate::event::{DateRange, EventId};
use crate::money::{ExchangeRate, Money, MoneyError};
use crate::state::{Line, State};
use crate::tags::{Filter, TagName, TagValue, Tags};

/// How a fee share was worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeeSplitBy {
    /// In proportion to the cost of the messages under the contract in the
    /// bill's range.
    Usage,
    /// By the contract's fixed shares.
    Fixed,
    /// In proportion to the cost of all priced messages in the bill's
    /// range, of any contract: the choice for a chat-only plan.
    AllUsage,
    /// Not spread: no usage in the bill's range to spread it over.
    Unsplit,
}

impl FeeSplitBy {
    /// The way as reports write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Fixed => "fixed",
            Self::AllUsage => "all_usage",
            Self::Unsplit => "unsplit",
        }
    }
}

/// A fee spread by usage rests on a thin base when that usage cost less
/// than this percent of the fee (ADR 0040): each unit of usage then carries
/// more than twenty of fee, so a few small runs decide where a whole seat
/// plan goes, such as a 360 Claude Team fee on 0.0032 of one person's
/// Claude Code use. Reports and bill checks warn and point to all usage or
/// fixed shares; the split itself stays as the contract says.
pub const THIN_BASE_PERCENT: u8 = 5;

/// Whether a fee spread over `base` rests on a thin base: usage that cost
/// something, but less than [`THIN_BASE_PERCENT`] of the fee. A base of
/// nothing is not thin: such a fee is not spread at all.
#[must_use]
pub fn thin_base(fee: Money, base: Money) -> bool {
    let scaled_base = i128::from(base.nanos()).checked_mul(100);
    let scaled_fee = i128::from(fee.nanos()).checked_mul(i128::from(THIN_BASE_PERCENT));
    match (scaled_base, scaled_fee) {
        (Some(base), Some(fee)) => base.is_positive() && base < fee,
        _ => false,
    }
}

/// One part of a flat contract's fee on one tag set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeShare {
    /// The bill whose fee this is a part of.
    pub bill: EventId,
    /// The flat contract.
    pub contract: TagValue,
    /// The first day of the bill's range: a report counts the part when
    /// its range holds this day.
    pub on: Date,
    /// The tags of the part, with `contract` the flat contract: those of
    /// the usage it was spread over, the fixed share's value closed under
    /// its defaults, or only the contract when unsplit.
    pub tags: Tags,
    pub amount: Money,
    pub by: FeeSplitBy,
    /// What the part was spread over: the cost of the usage on its tag set
    /// in the bill's range, when spread by usage. `None` for fixed shares
    /// and an unsplit fee.
    pub base: Option<Money>,
}

/// The messages of one provisioned model a bill names that have no
/// contract ([`State::fee_models_without_contract`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelWithoutContract {
    /// The model as the first such message names it.
    pub model: String,
    /// How many messages, each counted once however it is split.
    pub messages: usize,
    /// How many of them have no cost figure: not priced yet, or a count
    /// error. They add nothing to `cost`, which is no figure for them.
    pub not_priced: usize,
    /// What the others cost at the price table.
    pub cost: Money,
}

/// The fee of a bill, when known. A flat contract's bill: the bill's own,
/// else the contract's when the bill is for one whole month. A metered
/// contract's bill: only its own, such as provisioned throughput.
fn fee_of(bill: &Bill, terms: Option<&ContractTerms>) -> Option<Money> {
    let kind = terms
        .map(|terms| terms.kind)
        .or(bill.contract_kind)
        .unwrap_or(ContractKind::Metered);
    if kind != ContractKind::Flat {
        return bill.fee;
    }
    bill.fee.or_else(|| {
        terms
            .and_then(|terms| terms.fee)
            .filter(|_| bill.is_full_month())
    })
}

/// The models a metered bill's own fee bought capacity for, as messages
/// name them, compared without case. `None` for a flat contract's fee,
/// which follows all of its contract's messages.
pub(crate) fn provisioned_models(
    bill: &Bill,
    terms: Option<&ContractTerms>,
) -> Option<Vec<String>> {
    let kind = terms
        .map(|terms| terms.kind)
        .or(bill.contract_kind)
        .unwrap_or(ContractKind::Metered);
    (kind != ContractKind::Flat).then(|| {
        bill.fee_models
            .iter()
            .map(|model| model.trim().to_lowercase())
            .filter(|model| !model.is_empty())
            .collect()
    })
}

/// What one bill's fee pays of its messages' cost (ADR 0043): the part of
/// a message's price-table cost that a report counts once, inside the fee,
/// and leaves out of the cost beside it. A message of a provisioned model
/// the bill names ran on the capacity, so the fee paid all of it. Of the
/// other messages under the bill's contract in its range, the bill charged
/// some as usage (a seat plan's extra usage, a cloud's on-demand usage)
/// and the fee paid the rest; each carries its part of both by its cost.
/// What it pays of all the messages together is the check's `covered`, so
/// a contract's cost less this, plus its fee and what no message explains,
/// is its bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeePays {
    /// The bill's contract.
    pub contract: TagValue,
    /// The bill's range.
    pub range: DateRange,
    /// The provisioned models the bill names, compared without case.
    models: Vec<String>,
    /// The cost of the bill's messages of no named model.
    others: Money,
    /// The part of `others` the bill charged as usage, not paid by the fee.
    charged: Money,
}

impl FeePays {
    /// What the fee pays of one line's cost: all of it for a named
    /// provisioned model, else the line's cost less its part of what the
    /// bill charged as usage. `None` for a line under another contract or
    /// outside the bill's range.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a product does not fit.
    pub fn of(&self, line: &Line) -> Result<Option<Money>, MoneyError> {
        if line.contract() != Some(&self.contract) || !self.range.contains_moment(line.at) {
            return Ok(None);
        }
        if self.models.contains(&line.model.model.to_lowercase()) {
            return Ok(Some(line.amount));
        }
        let (Ok(charged), Ok(others)) = (
            u64::try_from(self.charged.nanos()),
            u64::try_from(self.others.nanos()),
        ) else {
            return Ok(Some(line.amount));
        };
        if others == 0 {
            return Ok(Some(line.amount));
        }
        let charged = line.amount.checked_mul_ratio(charged, others)?;
        line.amount.checked_sub(charged).map(Some)
    }
}

/// The usage one fee is spread over.
struct Base<'a> {
    contract: &'a TagValue,
    range: DateRange,
    all: bool,
    /// Only messages of these models, when `Some`; none at all when it
    /// names none.
    models: Option<Vec<String>>,
}

impl Base<'_> {
    fn holds(&self, line: &Line) -> bool {
        let in_base = self.all || line.contract() == Some(self.contract);
        let of_model = self.models.as_ref().is_none_or(|models| {
            let model = line.model.model.to_lowercase();
            models.contains(&model)
        });
        self.range.contains_moment(line.at) && in_base && of_model
    }
}

/// A part of a fee: its tag set, its amount and the weight it got.
type Part = (Tags, Money, u64);

/// Divides `fee` over weighted tag sets, dropping the parts that come to
/// nothing. `None` when no weight is above zero.
fn spread(fee: Money, weighted: Vec<(Tags, u64)>) -> Result<Option<Vec<Part>>, MoneyError> {
    let weights: Vec<u64> = weighted.iter().map(|(_, weight)| *weight).collect();
    let parts = match fee.allocate(&weights) {
        Ok(parts) => parts,
        Err(MoneyError::NoWeights) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some(
        weighted
            .into_iter()
            .zip(parts)
            .filter(|(_, part)| !part.is_zero())
            .map(|((tags, weight), part)| (tags, part, weight))
            .collect(),
    ))
}

impl State {
    /// Every fixed fee spread over tag sets, one part per tag set, for
    /// every bill whose fee is known and in the currency of the prices: a
    /// flat contract's fee, or a metered bill's own fee such as
    /// provisioned throughput. The parts of one bill add up to its fee. See
    /// [`Self::fee_shares_at`] for fees in another currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn fee_shares(&self) -> Result<Vec<FeeShare>, MoneyError> {
        self.fee_shares_at(&BTreeMap::new())
    }

    /// [`Self::fee_shares`], with a fee in another currency than the prices
    /// converted at its bill's rate, such as a seat plan invoiced in euros.
    /// `rates` holds the rate of each bill by its event id, to the currency
    /// of the prices, of the bill's last day; a fee whose bill has none is
    /// not spread.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit, or
    /// [`MoneyError::CurrencyMismatch`] for a rate from another currency.
    pub fn fee_shares_at(
        &self,
        rates: &BTreeMap<EventId, ExchangeRate>,
    ) -> Result<Vec<FeeShare>, MoneyError> {
        let mut shares = Vec::new();
        for bill in self.bills() {
            let contract = self.contract_of_bill(&bill.value);
            let terms = self.contracts().get(&contract);
            let Some(fee) = fee_of(&bill.value, terms) else {
                continue;
            };
            let fee = if fee.currency() == self.currency() {
                fee
            } else {
                match rates.get(&bill.id) {
                    Some(rate) if rate.to() == self.currency() => rate.convert(fee)?,
                    _ => continue,
                }
            };
            let fixed = match terms.and_then(|terms| terms.fee_shares.as_ref()) {
                Some(fixed) => spread(fee, self.fixed_weights(&contract, fixed))?
                    .map(|parts| (parts, FeeSplitBy::Fixed)),
                None => None,
            };
            let all = terms.is_some_and(|terms| terms.fee_follows_all_usage);
            let by_usage = if all {
                FeeSplitBy::AllUsage
            } else {
                FeeSplitBy::Usage
            };
            let base = Base {
                contract: &contract,
                range: bill.value.range,
                all,
                models: provisioned_models(&bill.value, terms),
            };
            let parts = match fixed {
                Some(parts) => Some(parts),
                None => spread(fee, self.usage_weights(&base)?)?.map(|parts| (parts, by_usage)),
            };
            let (parts, by) = parts.unwrap_or_else(|| {
                let mut tags = Tags::new();
                tags.insert(TagName::contract(), contract.clone());
                (vec![(tags, fee, 0)], FeeSplitBy::Unsplit)
            });
            let currency = self.currency();
            shares.extend(parts.into_iter().map(|(tags, amount, weight)| {
                FeeShare {
                    bill: bill.id.clone(),
                    contract: contract.clone(),
                    on: bill.value.range.from,
                    tags,
                    amount,
                    by,
                    base: matches!(by, FeeSplitBy::Usage | FeeSplitBy::AllUsage)
                        .then(|| i64::try_from(weight).ok())
                        .flatten()
                        .map(|nanos| Money::from_nanos(nanos, currency)),
                }
            }));
        }
        Ok(shares)
    }

    /// The tag sets of the usage a fee is spread over, weighted by what
    /// their messages cost: the messages under the contract in the range,
    /// of all usage in it when `all`, and only those of the provisioned
    /// models for a metered bill's own fee. The parts carry the fee's
    /// contract in place of the messages' own.
    fn usage_weights(&self, base: &Base<'_>) -> Result<Vec<(Tags, u64)>, MoneyError> {
        let mut weights: BTreeMap<Tags, u64> = BTreeMap::new();
        for line in self.lines().iter().filter(|line| base.holds(line)) {
            let Ok(weight) = u64::try_from(line.amount.nanos()) else {
                continue;
            };
            let mut tags = line.tags.clone();
            tags.insert(TagName::contract(), base.contract.clone());
            let sum = weights.entry(tags).or_insert(0);
            *sum = sum.checked_add(weight).ok_or(MoneyError::Overflow)?;
        }
        Ok(weights.into_iter().collect())
    }

    /// The cost a bill's fee is spread over when it follows usage: the
    /// messages under its contract in its range, all messages in the range
    /// for a plan set to follow all usage, or the messages of the
    /// provisioned models for a metered bill's own fee (ADR 0043). `None`
    /// for fixed shares and a bill with no fee.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn fee_base(&self, bill: &Bill) -> Result<Option<Money>, MoneyError> {
        let contract = self.contract_of_bill(bill);
        let terms = self.contracts().get(&contract);
        if fee_of(bill, terms).is_none() || terms.is_some_and(|terms| terms.fee_shares.is_some()) {
            return Ok(None);
        }
        let base = Base {
            contract: &contract,
            range: bill.range,
            all: terms.is_some_and(|terms| terms.fee_follows_all_usage),
            models: provisioned_models(bill, terms),
        };
        let lines = self.lines();
        let amounts = lines
            .iter()
            .filter(|line| base.holds(line))
            .map(|line| line.amount);
        Money::sum(amounts, self.currency()).map(Some)
    }

    /// The messages of the provisioned models a metered bill's own fee
    /// names that have no contract in the bill's range, one entry per
    /// model as the bill names it. A provisioned fee only reaches messages
    /// under the bill's contract, and a message whose agent names no
    /// provider, such as Codex on an Azure deployment, gets none: the
    /// provider is never guessed (ADR 0028), so the bill's card names these
    /// and offers a rule. Empty for a flat contract's fee and a bill that
    /// names no models.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn fee_models_without_contract(
        &self,
        bill: &Bill,
    ) -> Result<Vec<ModelWithoutContract>, MoneyError> {
        let contract = self.contract_of_bill(bill);
        let terms = self.contracts().get(&contract);
        let models = provisioned_models(bill, terms).unwrap_or_default();
        self.without_contract(bill, |_, name| models.iter().any(|model| model == name))
    }

    /// The messages in a bill's range that have no contract and no
    /// provider, of each model the price table prices under the bill's
    /// provider and no other, one entry per model: an on-demand cloud
    /// deployment such as Codex on an Azure deployment priced under
    /// `azure_foundry`. The provider is never guessed (ADR 0028): the
    /// bill's card names these and offers a rule, as for a provisioned
    /// model. A model the bill's fee names is left out: its own list has
    /// it. Empty for a flat contract's bill: a seat plan never takes
    /// metered usage (ADR 0045).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn priced_models_without_contract(
        &self,
        bill: &Bill,
    ) -> Result<Vec<ModelWithoutContract>, MoneyError> {
        let contract = self.contract_of_bill(bill);
        let terms = self.contracts().get(&contract);
        // A seat plan never pays for usage the price table prices (ADR 0045).
        let Some(provisioned) = provisioned_models(bill, terms) else {
            return Ok(Vec::new());
        };
        let provider = bill.provider.as_str();
        self.without_contract(bill, |line, name| {
            if line.model.provider.is_some() || provisioned.iter().any(|model| model == name) {
                return false;
            }
            let providers = self
                .prices()
                .providers_of(&line.model.model, crate::price::date_of(line.at));
            providers.len() == 1 && providers.contains(provider)
        })
    }

    /// The messages with no contract in a bill's range that `keep` takes,
    /// given the line and its model in lower case, one entry per model.
    fn without_contract(
        &self,
        bill: &Bill,
        keep: impl Fn(&Line, &str) -> bool,
    ) -> Result<Vec<ModelWithoutContract>, MoneyError> {
        let mut found: BTreeMap<String, ModelWithoutContract> = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        for line in self
            .lines()
            .iter()
            .filter(|line| line.contract().is_none() && bill.range.contains_moment(line.at))
        {
            let name = line.model.model.to_lowercase();
            if !keep(line, &name) {
                continue;
            }
            let entry = found.entry(name).or_insert_with(|| ModelWithoutContract {
                model: line.model.model.clone(),
                messages: 0,
                not_priced: 0,
                cost: Money::zero(self.currency()),
            });
            entry.cost = entry.cost.checked_add(line.amount)?;
            if seen.insert(line.key()) {
                entry.messages = entry.messages.checked_add(1).ok_or(MoneyError::Overflow)?;
                if line.cost_label != crate::price::CostLabel::Priced {
                    entry.not_priced = entry
                        .not_priced
                        .checked_add(1)
                        .ok_or(MoneyError::Overflow)?;
                }
            }
        }
        Ok(found.into_values().collect())
    }

    /// What a bill's fee pays of its messages (ADR 0043), for a bill whose
    /// check knows what the fee covered: a flat contract's bill with a
    /// known fee, or a metered bill with a fee of its own such as
    /// provisioned throughput. `None` for any other bill. The bill must be
    /// in the currency of the prices.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for a bill in another currency, or
    /// [`MoneyError::Overflow`].
    pub fn fee_pays(&self, bill: &Bill) -> Result<Option<FeePays>, MoneyError> {
        let check = self.reconcile(bill)?;
        let Some(covered) = check.covered else {
            return Ok(None);
        };
        let terms = self.contracts().get(&check.contract);
        let models = provisioned_models(bill, terms).unwrap_or_default();
        let lines = self.lines();
        let named = lines
            .iter()
            .filter(|line| {
                line.contract() == Some(&check.contract)
                    && bill.range.contains_moment(line.at)
                    && models.contains(&line.model.model.to_lowercase())
            })
            .map(|line| line.amount);
        let named = Money::sum(named, self.currency())?;
        Ok(Some(FeePays {
            others: check.messages.checked_sub(named)?,
            charged: check.messages.checked_sub(covered)?,
            contract: check.contract,
            range: bill.range,
            models,
        }))
    }

    /// The fixed shares' values closed under their defaults, with the
    /// contract, weighted by their percents, and the share on no value with
    /// only the contract.
    fn fixed_weights(&self, contract: &TagValue, fixed: &FeeShares) -> Vec<(Tags, u64)> {
        let mut unassigned = Tags::new();
        unassigned.insert(TagName::contract(), contract.clone());
        fixed
            .percents
            .iter()
            .map(|(value, percent)| {
                let mut tags = Tags::new();
                tags.insert(fixed.by.clone(), value.clone());
                let mut closed = self.values().close_tags(&tags);
                closed.insert(TagName::contract(), contract.clone());
                (closed, u64::from(*percent))
            })
            .chain(std::iter::once((unassigned, u64::from(fixed.unassigned))))
            .collect()
    }

    /// The fee shares a filter and a window select: `F ⊆ tags` and the
    /// bill's first day in `w`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn fees(&self, filter: &Filter, window: DateRange) -> Result<Vec<FeeShare>, MoneyError> {
        self.fees_at(filter, window, &BTreeMap::new())
    }

    /// [`Self::fees`] with fees in another currency converted at their
    /// bill's rate ([`Self::fee_shares_at`]).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] or [`MoneyError::CurrencyMismatch`].
    pub fn fees_at(
        &self,
        filter: &Filter,
        window: DateRange,
        rates: &BTreeMap<EventId, ExchangeRate>,
    ) -> Result<Vec<FeeShare>, MoneyError> {
        Ok(self
            .fee_shares_at(rates)?
            .into_iter()
            .filter(|share| filter.matches(&share.tags) && window.contains(share.on))
            .collect())
    }

    /// The fee shares of a filter and window partitioned by the values of
    /// one tag name. The `None` line holds the parts without the tag, such
    /// as a fee of a month with no usage: "not on a client".
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] if a sum does not fit.
    pub fn fees_by_tag(
        &self,
        filter: &Filter,
        window: DateRange,
        by: &TagName,
    ) -> Result<Vec<(Option<TagValue>, Money)>, MoneyError> {
        let mut groups: BTreeMap<Option<TagValue>, Money> = BTreeMap::new();
        for share in self.fees(filter, window)? {
            let group = groups
                .entry(share.tags.get(by).cloned())
                .or_insert_with(|| Money::zero(self.currency()));
            *group = group.checked_add(share.amount)?;
        }
        Ok(groups.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Event, Record};
    use crate::message::{Message, MessageId, ModelRef, SessionFacts, SessionId, Signals};
    use crate::money::Currency;
    use crate::price::{PriceRow, PriceSource};
    use crate::tokens::{TokenCounts, TokenKind};
    use crate::values::TagValueRecord;
    use time::OffsetDateTime;
    use time::macros::{date, datetime};

    const JANUARY: OffsetDateTime = datetime!(2026-01-01 00:00 UTC);
    const MAY: OffsetDateTime = datetime!(2026-05-01 00:00 UTC);

    fn usd(text: &str) -> Money {
        Money::parse(text, Currency::USD).unwrap()
    }

    fn key(text: &str) -> TagValue {
        TagValue::new(text).unwrap()
    }

    fn tags(pairs: &[&str]) -> Tags {
        Tags::parse(pairs.iter().copied()).unwrap()
    }

    fn march() -> DateRange {
        DateRange::new(date!(2026 - 03 - 01), date!(2026 - 03 - 31)).unwrap()
    }

    fn value(name: &str, key_text: &str, defaults: &[&str], terms: Option<ContractTerms>) -> Event {
        Event::new(
            &format!("v-{name}-{key_text}"),
            JANUARY,
            Record::TagValue(TagValueRecord {
                name: TagName::new(name).unwrap(),
                key: key(key_text),
                title: None,
                description: None,
                source_id: None,
                source_status: None,
                defaults: tags(defaults),
                contract: terms,
            }),
        )
        .unwrap()
    }

    fn flat(fee: Option<&str>, fee_shares: Option<FeeShares>) -> ContractTerms {
        ContractTerms {
            provider: "anthropic".to_owned(),
            kind: ContractKind::Flat,
            fee: fee.map(usd),
            fee_shares,
            fee_follows_all_usage: false,
        }
    }

    fn message(id: &str, person: &str, at: OffsetDateTime, millions: u64, sent: &[&str]) -> Event {
        Event::new(
            id,
            at,
            Record::Message(Box::new(Message {
                session_id: SessionId::new(id).unwrap(),
                message_id: MessageId::new("1").unwrap(),
                person: key(person),
                model: ModelRef::new("anthropic", "claude-sonnet-4-5"),
                tokens: Some(
                    TokenCounts::new().with(TokenKind::INPUT, millions.saturating_mul(1_000_000)),
                ),
                at,
                agent_harness: "claude-code".to_owned(),
                agent_name: None,
                reported_cost: None,
                tags: tags(sent),
                signals: Signals::default(),
                session: SessionFacts::default(),
                received: None,
            })),
        )
        .unwrap()
    }

    fn bill(id: &str, contract: &str, range: DateRange, fee: Option<&str>) -> Event {
        Event::new(
            id,
            JANUARY,
            Record::Bill(Bill {
                provider: "anthropic".to_owned(),
                contract: Some(key(contract)),
                contract_kind: None,
                range,
                amount: usd("150"),
                fee: fee.map(usd),
                extra_usage: None,
                fee_models: Vec::new(),
            }),
        )
        .unwrap()
    }

    /// Prices at 10 a million; acme's project shop and globex's project
    /// portal; Mara 3 million on shop (30), Tom 1 million on portal (10)
    /// and 1 million on nothing (10), all in March.
    fn world(team: Option<ContractTerms>) -> Vec<Event> {
        vec![
            Event::new(
                "p1",
                JANUARY,
                Record::PriceRow(PriceRow {
                    provider: "anthropic".to_owned(),
                    model: "claude-sonnet-4-5".to_owned(),
                    kind: TokenKind::INPUT,
                    per_million: usd("10"),
                    valid_from: date!(2026 - 01 - 01),
                    source: PriceSource::Managed,
                    contract: None,
                    attribute: None,
                }),
            )
            .unwrap(),
            value("client", "acme", &[], None),
            value("client", "globex", &[], None),
            value("project", "shop", &["client=acme"], None),
            value("project", "portal", &["client=globex"], None),
            value(
                "contract",
                "api",
                &[],
                Some(ContractTerms::metered("anthropic")),
            ),
            value("contract", "team", &[], team),
            message(
                "m1",
                "mara",
                datetime!(2026-03-02 10:00 UTC),
                3,
                &["project=shop", "contract=api"],
            ),
            message(
                "m2",
                "tom",
                datetime!(2026-03-31 23:00 UTC),
                1,
                &["project=portal", "contract=team"],
            ),
            message(
                "m3",
                "tom",
                datetime!(2026-03-10 10:00 UTC),
                1,
                &["contract=api"],
            ),
            // April usage stays out of March's spread.
            message(
                "m4",
                "tom",
                datetime!(2026-04-01 00:00 UTC),
                7,
                &["project=portal", "contract=api"],
            ),
        ]
    }

    fn fold(events: &[Event]) -> State {
        State::fold(events, MAY, Currency::USD).unwrap()
    }

    /// The fee shares by one name, with `-` for the parts without it.
    fn by(state: &State, name: &str, window: DateRange) -> Vec<(String, Money)> {
        state
            .fees_by_tag(&Filter(Tags::new()), window, &TagName::new(name).unwrap())
            .unwrap()
            .into_iter()
            .map(|(key, amount)| (key.map_or_else(|| "-".to_owned(), String::from), amount))
            .collect()
    }

    fn some(text: &str) -> String {
        text.to_owned()
    }

    #[test]
    fn a_fee_follows_the_messages_under_its_contract() {
        let mut events = world(Some(flat(Some("100"), None)));
        // Mara's March message on shop moves to the plan too: 30 of 40.
        events.push(message(
            "m5",
            "mara",
            datetime!(2026-03-05 10:00 UTC),
            3,
            &["project=shop", "contract=team"],
        ));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(
            by(&state, "client", march()),
            vec![(some("acme"), usd("75")), (some("globex"), usd("25"))]
        );
        assert_eq!(
            by(&state, "person", march()),
            vec![(some("mara"), usd("75")), (some("tom"), usd("25"))]
        );
        assert_eq!(
            by(&state, "contract", march()),
            vec![(some("team"), usd("100"))]
        );
        let shares = state
            .fees(&Filter(tags(&["client=acme"])), march())
            .unwrap();
        assert_eq!(shares.len(), 1);
        let acme = shares.first().unwrap();
        assert_eq!(acme.by, FeeSplitBy::Usage);
        assert_eq!(acme.on, date!(2026 - 03 - 01));
        assert_eq!(acme.bill.as_str(), "b1");
        assert_eq!(acme.contract, key("team"));
        assert_eq!(acme.tags.get(&TagName::project()), Some(&key("shop")));
        // A window that does not hold the bill's first day has no fee.
        let april = DateRange::new(date!(2026 - 04 - 01), date!(2026 - 04 - 30)).unwrap();
        assert!(by(&state, "client", april).is_empty());
        let late_march = DateRange::new(date!(2026 - 03 - 02), date!(2026 - 03 - 31)).unwrap();
        assert!(by(&state, "client", late_march).is_empty());
        let first_day = DateRange::day(date!(2026 - 03 - 01));
        assert_eq!(by(&state, "client", first_day).len(), 2);
    }

    #[test]
    fn two_seat_plans_stay_with_their_own_messages() {
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(value(
            "contract",
            "seats",
            &[],
            Some(flat(Some("40"), None)),
        ));
        events.push(message(
            "m5",
            "mara",
            datetime!(2026-03-05 10:00 UTC),
            2,
            &["project=shop", "contract=seats"],
        ));
        events.push(bill("b1", "team", march(), None));
        events.push(bill("b2", "seats", march(), None));
        let state = fold(&events);
        // Tom's portal message is the team plan's only one, Mara's shop
        // message the seats plan's only one.
        assert_eq!(
            by(&state, "contract", march()),
            vec![(some("seats"), usd("40")), (some("team"), usd("100"))]
        );
        assert_eq!(
            by(&state, "person", march()),
            vec![(some("mara"), usd("40")), (some("tom"), usd("100"))]
        );
    }

    #[test]
    fn a_plan_with_no_messages_of_its_own_is_unassigned_overhead() {
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(value("contract", "chat", &[], Some(flat(Some("50"), None))));
        events.push(bill("b1", "chat", march(), None));
        let state = fold(&events);
        // Other plans' usage carries none of it: one part on the contract.
        assert_eq!(by(&state, "client", march()), vec![(some("-"), usd("50"))]);
        let shares = state.fee_shares().unwrap();
        assert_eq!(shares.len(), 1);
        let only = shares.first().unwrap();
        assert_eq!(only.by, FeeSplitBy::Unsplit);
        assert_eq!(only.tags, tags(&["contract=chat"]));
        // A plan whose own messages are not priced is unassigned too.
        let mut events = world(Some(flat(Some("50"), None)));
        events.retain(|event| event.id.as_str() != "m2");
        events.push(
            Event::new(
                "m6",
                datetime!(2026-03-31 23:00 UTC),
                Record::Message(Box::new(Message {
                    session_id: SessionId::new("m6").unwrap(),
                    message_id: MessageId::new("1").unwrap(),
                    person: key("tom"),
                    model: ModelRef::new("anthropic", "claude-unknown"),
                    tokens: Some(TokenCounts::new().with(TokenKind::INPUT, 1_000_000)),
                    at: datetime!(2026-03-31 23:00 UTC),
                    agent_harness: "claude-code".to_owned(),
                    agent_name: None,
                    reported_cost: None,
                    tags: tags(&["contract=team"]),
                    signals: Signals::default(),
                    session: SessionFacts::default(),
                    received: None,
                })),
            )
            .unwrap(),
        );
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(by(&state, "client", march()), vec![(some("-"), usd("50"))]);
    }

    #[test]
    fn a_chat_only_plan_can_follow_all_usage() {
        let chat = ContractTerms {
            fee_follows_all_usage: true,
            ..flat(Some("50"), None)
        };
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(value("contract", "chat", &[], Some(chat.clone())));
        events.push(bill("b1", "chat", march(), None));
        let state = fold(&events);
        // March's 50 of usage of any contract: shop 30, portal 10, none 10.
        assert_eq!(
            by(&state, "client", march()),
            vec![
                (some("-"), usd("10")),
                (some("acme"), usd("30")),
                (some("globex"), usd("10"))
            ]
        );
        let shares = state.fee_shares().unwrap();
        assert!(shares.iter().all(|share| share.by == FeeSplitBy::AllUsage));
        // Every part carries the chat plan and the cost it was spread over.
        assert!(shares.iter().all(|share| share.contract == key("chat")
            && share.tags.get(&TagName::contract()) == Some(&key("chat"))));
        let shop = shares
            .iter()
            .find(|share| share.tags.get(&TagName::project()) == Some(&key("shop")))
            .unwrap();
        assert_eq!(shop.base, Some(usd("30")));
        assert_eq!(FeeSplitBy::AllUsage.as_str(), "all_usage");
        // Fixed shares win over following all usage.
        let fixed = FeeShares {
            by: TagName::client(),
            percents: [(key("globex"), 100)].into_iter().collect(),
            unassigned: 0,
        };
        let mut events = world(None);
        events.push(value(
            "contract",
            "chat",
            &[],
            Some(ContractTerms {
                fee_shares: Some(fixed),
                ..chat
            }),
        ));
        events.push(bill("b1", "chat", march(), None));
        let state = fold(&events);
        assert_eq!(
            by(&state, "client", march()),
            vec![(some("globex"), usd("50"))]
        );
    }

    #[test]
    fn a_part_spread_by_usage_names_its_base() {
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(value("contract", "chat", &[], Some(flat(Some("50"), None))));
        events.push(bill("b1", "team", march(), None));
        events.push(bill("b2", "chat", march(), None));
        let state = fold(&events);
        let shares = state.fee_shares().unwrap();
        let team: Vec<_> = shares
            .iter()
            .filter(|share| share.bill.as_str() == "b1")
            .collect();
        // Tom's one team message cost 10.
        assert_eq!(team.len(), 1);
        assert_eq!(team.first().unwrap().base, Some(usd("10")));
        let chat: Vec<_> = shares
            .iter()
            .filter(|share| share.bill.as_str() == "b2")
            .collect();
        assert_eq!(chat.len(), 1);
        assert_eq!(chat.first().unwrap().base, None);
        let fixed = FeeShares {
            by: TagName::client(),
            percents: [(key("acme"), 100)].into_iter().collect(),
            unassigned: 0,
        };
        let mut events = world(Some(flat(Some("100"), Some(fixed))));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert!(
            state
                .fee_shares()
                .unwrap()
                .iter()
                .all(|share| share.base.is_none())
        );
    }

    #[test]
    fn the_bills_own_fee_wins_and_a_part_month_needs_one() {
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(bill("b1", "team", march(), Some("50")));
        let state = fold(&events);
        let total = Money::sum(
            by(&state, "client", march())
                .into_iter()
                .map(|(_, amount)| amount),
            Currency::USD,
        )
        .unwrap();
        assert_eq!(total, usd("50"));

        let half = DateRange::new(date!(2026 - 03 - 01), date!(2026 - 03 - 15)).unwrap();
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(bill("b1", "team", half, None));
        assert!(fold(&events).fee_shares().unwrap().is_empty());
    }

    #[test]
    fn a_fee_in_another_currency_is_spread_at_its_bills_rate() {
        let euros = |text: &str| Money::parse(text, Currency::EUR).unwrap();
        let mut events = world(Some(flat(None, None)));
        events.push(
            Event::new(
                "b1",
                JANUARY,
                Record::Bill(Bill {
                    provider: "anthropic".to_owned(),
                    contract: Some(key("team")),
                    contract_kind: None,
                    range: march(),
                    amount: euros("80"),
                    fee: Some(euros("80")),
                    extra_usage: None,
                    fee_models: Vec::new(),
                }),
            )
            .unwrap(),
        );
        let state = fold(&events);
        // Without its rate the fee is not spread.
        assert!(state.fee_shares().unwrap().is_empty());
        let mut rates = BTreeMap::new();
        rates.insert(
            EventId::new("b1").unwrap(),
            ExchangeRate::new(Currency::EUR, Currency::USD, "1.25").unwrap(),
        );
        let shares = state
            .fees_at(&Filter(Tags::new()), march(), &rates)
            .unwrap();
        let total = Money::sum(shares.iter().map(|share| share.amount), Currency::USD).unwrap();
        assert_eq!(total, usd("100"));
        // All of it on the plan's own message (ADR 0040).
        assert_eq!(shares.len(), 1);
        // A rate to another currency than the prices spreads nothing.
        let mut wrong = BTreeMap::new();
        wrong.insert(
            EventId::new("b1").unwrap(),
            ExchangeRate::new(Currency::EUR, Currency::new("GBP").unwrap(), "0.85").unwrap(),
        );
        assert!(state.fee_shares_at(&wrong).unwrap().is_empty());
    }

    #[test]
    fn fixed_shares_win_over_usage() {
        let fixed = FeeShares {
            by: TagName::client(),
            percents: [(key("acme"), 25), (key("globex"), 75)]
                .into_iter()
                .collect(),
            unassigned: 0,
        };
        let mut events = world(Some(flat(Some("120"), Some(fixed))));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(
            by(&state, "client", march()),
            vec![(some("acme"), usd("30")), (some("globex"), usd("90"))]
        );
        assert!(
            state
                .fee_shares()
                .unwrap()
                .iter()
                .all(|share| share.by == FeeSplitBy::Fixed)
        );
        // Fixed shares are on clients, not people.
        assert_eq!(by(&state, "person", march()), vec![(some("-"), usd("120"))]);

        // Shares of nothing fall back to usage: the plan's own message.
        let none = FeeShares {
            by: TagName::client(),
            percents: [(key("acme"), 0)].into_iter().collect(),
            unassigned: 0,
        };
        let mut events = world(Some(flat(Some("120"), Some(none))));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(
            by(&state, "client", march()),
            vec![(some("globex"), usd("120"))]
        );
    }

    #[test]
    fn a_fixed_share_on_no_value_stays_on_no_client() {
        let fixed = FeeShares {
            by: TagName::client(),
            percents: [(key("acme"), 70)].into_iter().collect(),
            unassigned: 30,
        };
        let mut events = world(Some(flat(Some("120"), Some(fixed))));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(
            by(&state, "client", march()),
            vec![(some("-"), usd("36")), (some("acme"), usd("84"))]
        );
        let shares = state.fee_shares().unwrap();
        assert!(shares.iter().all(|share| share.by == FeeSplitBy::Fixed));
        let internal = shares
            .iter()
            .find(|share| share.tags.get(&TagName::client()).is_none())
            .unwrap();
        assert_eq!(
            internal.tags.iter().collect::<Vec<_>>(),
            vec![(&TagName::contract(), &key("team"))]
        );
        // All of it on no value: one part, still fixed.
        let all = FeeShares {
            by: TagName::client(),
            percents: BTreeMap::new(),
            unassigned: 100,
        };
        let mut events = world(Some(flat(Some("120"), Some(all))));
        events.push(bill("b1", "team", march(), None));
        let state = fold(&events);
        assert_eq!(by(&state, "client", march()), vec![(some("-"), usd("120"))]);
        assert_eq!(
            state.fee_shares().unwrap().first().unwrap().by,
            FeeSplitBy::Fixed
        );
    }

    #[test]
    fn a_base_under_five_percent_of_the_fee_is_thin() {
        assert_eq!(THIN_BASE_PERCENT, 5);
        // 5 of 100 is exactly the line: not thin.
        assert!(!thin_base(usd("100"), usd("5")));
        assert!(thin_base(usd("100"), usd("4.999999999")));
        assert!(thin_base(usd("360"), usd("0.0032")));
        assert!(!thin_base(usd("100"), usd("400")));
        // No usage: the fee is not spread, so it is not thin.
        assert!(!thin_base(usd("100"), usd("0")));
        assert!(!thin_base(usd("100"), usd("-1")));
        assert!(!thin_base(usd("0"), usd("0.01")));
        // The extremes do not overflow.
        let most = Money::from_nanos(i64::MAX, Currency::USD);
        assert!(thin_base(most, usd("1")));
        assert!(!thin_base(usd("1"), most));
    }

    #[test]
    fn a_month_without_usage_leaves_the_fee_unsplit() {
        let mut events = world(Some(flat(Some("100"), None)));
        let february = DateRange::new(date!(2026 - 02 - 01), date!(2026 - 02 - 28)).unwrap();
        events.push(bill("b1", "team", february, None));
        let state = fold(&events);
        let shares = state.fee_shares().unwrap();
        assert_eq!(shares.len(), 1);
        let only = shares.first().unwrap();
        assert_eq!(only.by, FeeSplitBy::Unsplit);
        assert_eq!(only.tags, tags(&["contract=team"]));
        assert_eq!(only.amount, usd("100"));
        assert_eq!(
            by(&state, "client", february),
            vec![(some("-"), usd("100"))]
        );
    }

    #[test]
    fn zero_fees_and_other_currencies_spread_nothing() {
        let mut events = world(Some(flat(Some("0"), None)));
        events.push(bill("b1", "team", march(), None));
        events.push(bill("b2", "api", march(), None));
        assert!(fold(&events).fee_shares().unwrap().is_empty());

        let mut events = world(Some(flat(None, None)));
        events.push(bill("b1", "team", march(), None));
        assert!(fold(&events).fee_shares().unwrap().is_empty());

        let mut events = world(Some(flat(None, None)));
        events.push(
            Event::new(
                "b3",
                JANUARY,
                Record::Bill(Bill {
                    provider: "anthropic".to_owned(),
                    contract: Some(key("team")),
                    contract_kind: None,
                    range: march(),
                    amount: Money::parse("90", Currency::EUR).unwrap(),
                    fee: Some(Money::parse("90", Currency::EUR).unwrap()),
                    extra_usage: None,
                    fee_models: Vec::new(),
                }),
            )
            .unwrap(),
        );
        assert!(fold(&events).fee_shares().unwrap().is_empty());

        // A bill that creates its flat contract spreads its own fee.
        let mut events = world(None);
        events.retain(|event| event.id.as_str() != "v-contract-team");
        events.push(
            Event::new(
                "b4",
                JANUARY,
                Record::Bill(Bill {
                    provider: "anthropic".to_owned(),
                    contract: Some(key("seats")),
                    contract_kind: Some(ContractKind::Flat),
                    range: march(),
                    amount: usd("10"),
                    fee: Some(usd("10")),
                    extra_usage: None,
                    fee_models: Vec::new(),
                }),
            )
            .unwrap(),
        );
        assert_eq!(
            by(&fold(&events), "contract", march()),
            vec![(some("seats"), usd("10"))]
        );
    }

    fn provisioned(id: &str, range: DateRange, fee: &str, models: &[&str]) -> Event {
        let mut event = bill(id, "api", range, Some(fee));
        if let Record::Bill(bill) = &mut event.record {
            bill.fee_models = models.iter().map(|model| (*model).to_owned()).collect();
        }
        event
    }

    #[test]
    fn a_metered_bills_own_fee_follows_its_provisioned_models_messages() {
        // Provisioned throughput for claude-sonnet-4-5 on the api
        // contract's bill: Mara's 30 on shop and Tom's 10 on no project are
        // its March messages of that model. Case does not matter.
        let mut events = world(Some(flat(None, None)));
        events.push(provisioned("b1", march(), "40", &[" Claude-Sonnet-4-5 "]));
        let state = fold(&events);
        assert_eq!(
            by(&state, "person", march()),
            vec![(some("mara"), usd("30")), (some("tom"), usd("10"))]
        );
        assert_eq!(
            by(&state, "contract", march()),
            vec![(some("api"), usd("40"))]
        );
        assert!(
            state
                .fee_shares()
                .unwrap()
                .iter()
                .all(|share| share.by == FeeSplitBy::Usage)
        );
        let Some(Record::Bill(b1)) = events.last().map(|event| &event.record) else {
            panic!("no bill");
        };
        assert_eq!(state.fee_base(b1).unwrap(), Some(usd("40")));
        // A metered contract with a fee in its terms gives none to a bill
        // without one: only the bill's own fee counts.
        let mut terms = ContractTerms::metered("anthropic");
        terms.fee = Some(usd("70"));
        let mut events = world(Some(terms));
        events.push(bill("b2", "team", march(), None));
        let state = fold(&events);
        assert!(state.fee_shares().unwrap().is_empty());
        let Some(Record::Bill(b2)) = events.last().map(|event| &event.record) else {
            panic!("no bill");
        };
        assert_eq!(state.fee_base(b2).unwrap(), None);
        // A month with none of the contract's messages leaves it unsplit.
        let mut events = world(Some(flat(None, None)));
        let february = DateRange::new(date!(2026 - 02 - 01), date!(2026 - 02 - 28)).unwrap();
        events.push(provisioned("b3", february, "25", &["claude-sonnet-4-5"]));
        let shares = fold(&events).fee_shares().unwrap();
        assert_eq!(shares.len(), 1);
        let only = shares.first().unwrap();
        assert_eq!(only.by, FeeSplitBy::Unsplit);
        assert_eq!(only.tags, tags(&["contract=api"]));
        assert_eq!(only.amount, usd("25"));
    }

    /// A message of `model` that names no provider and has no contract,
    /// such as Codex on an Azure deployment.
    fn no_provider(id: &str, at: OffsetDateTime, model: &str, millions: u64) -> Event {
        let mut event = message(id, "bob", at, millions, &[]);
        if let Record::Message(sent) = &mut event.record {
            sent.model = ModelRef {
                provider: None,
                model: model.to_owned(),
            };
        }
        event
    }

    /// A session split in two equal parts, on shop and on portal.
    fn halves(id: &str, session: &str) -> Event {
        Event::new(
            id,
            JANUARY,
            Record::Split(crate::split::Split {
                target: crate::split::SplitTarget::Session(SessionId::new(session).unwrap()),
                parts: vec![
                    crate::split::SplitPart {
                        weight: 1,
                        tags: tags(&["project=shop"]),
                    },
                    crate::split::SplitPart {
                        weight: 1,
                        tags: tags(&["project=portal"]),
                    },
                ],
            }),
        )
        .unwrap()
    }

    /// gpt51-ptu priced at 10 a million, the only provider with a row.
    fn ptu_price() -> Event {
        Event::new(
            "p2",
            JANUARY,
            Record::PriceRow(PriceRow {
                provider: "anthropic".to_owned(),
                model: "gpt51-ptu".to_owned(),
                kind: TokenKind::INPUT,
                per_million: usd("10"),
                valid_from: date!(2026 - 01 - 01),
                source: PriceSource::Organization,
                contract: None,
                attribute: None,
            }),
        )
        .unwrap()
    }

    #[test]
    fn a_provisioned_models_messages_without_a_contract_are_named() {
        // Two contracts of anthropic, so no message falls back onto one.
        // gpt51-ptu sends no provider: three of its messages in March, one
        // split in two parts, one in April; other-model in March too.
        let mut events = world(Some(flat(None, None)));
        events.push(no_provider(
            "c1",
            datetime!(2026-03-05 10:00 UTC),
            "gpt51-ptu",
            1,
        ));
        events.push(no_provider(
            "c2",
            datetime!(2026-03-06 10:00 UTC),
            "gpt51-ptu",
            2,
        ));
        events.push(no_provider(
            "c3",
            datetime!(2026-04-02 10:00 UTC),
            "gpt51-ptu",
            4,
        ));
        events.push(no_provider(
            "c4",
            datetime!(2026-03-07 10:00 UTC),
            "other-model",
            8,
        ));
        events.push(halves("s1", "c1"));
        // Price gpt51-ptu wherever it runs: 10 a million.
        events.push(ptu_price());
        events.push(provisioned(
            "b1",
            march(),
            "40",
            &["claude-sonnet-4-5", " Gpt51-Ptu "],
        ));
        let state = fold(&events);
        let Some(Record::Bill(b1)) = events.last().map(|event| &event.record) else {
            panic!("no bill");
        };
        let found = state.fee_models_without_contract(b1).unwrap();
        assert_eq!(
            found,
            vec![ModelWithoutContract {
                model: "gpt51-ptu".to_owned(),
                messages: 2,
                not_priced: 0,
                cost: usd("30"),
            }]
        );
        // A bill that names none of them, and a flat contract's fee, name
        // nothing.
        let mut other = b1.clone();
        other.fee_models = vec!["claude-sonnet-4-5".to_owned()];
        assert!(
            state
                .fee_models_without_contract(&other)
                .unwrap()
                .is_empty()
        );
        let mut seats = b1.clone();
        seats.contract = Some(key("team"));
        assert!(
            state
                .fee_models_without_contract(&seats)
                .unwrap()
                .is_empty()
        );
        // Messages with a contract are not named, whatever their model.
        let mut sonnet = b1.clone();
        sonnet.fee_models = vec!["claude-sonnet-4-5".to_owned(), "other-model".to_owned()];
        let found = state.fee_models_without_contract(&sonnet).unwrap();
        // other-model has no price row: one message, not priced yet.
        assert_eq!(
            found,
            vec![ModelWithoutContract {
                model: "other-model".to_owned(),
                messages: 1,
                not_priced: 1,
                cost: usd("0"),
            }]
        );
    }

    /// A row of the organization's own pricing `model` under `provider`
    /// at 10 a million.
    fn own_price(id: &str, provider: &str, model: &str) -> Event {
        Event::new(
            id,
            JANUARY,
            Record::PriceRow(PriceRow {
                provider: provider.to_owned(),
                model: model.to_owned(),
                kind: TokenKind::INPUT,
                per_million: usd("10"),
                valid_from: date!(2026 - 01 - 01),
                source: PriceSource::Organization,
                contract: None,
                attribute: None,
            }),
        )
        .unwrap()
    }

    #[test]
    fn an_on_demand_model_priced_under_the_bills_provider_alone_is_named() {
        // Two contracts of anthropic, so no message falls back onto one.
        // gpt51-dz is priced under anthropic only, gpt-shared under
        // anthropic and openai, gpt51-ptu is the provisioned model the
        // bill names, other-model has no price.
        let mut events = world(Some(flat(None, None)));
        for (id, at, model, millions) in [
            ("c1", datetime!(2026-03-05 10:00 UTC), "gpt51-dz", 1),
            ("c2", datetime!(2026-03-06 10:00 UTC), "GPT51-DZ", 2),
            ("c3", datetime!(2026-04-02 10:00 UTC), "gpt51-dz", 4),
            ("c4", datetime!(2026-03-07 10:00 UTC), "gpt51-ptu", 8),
            ("c5", datetime!(2026-03-08 10:00 UTC), "gpt-shared", 16),
            ("c6", datetime!(2026-03-09 10:00 UTC), "other-model", 32),
        ] {
            events.push(no_provider(id, at, model, millions));
        }
        // The same name sent with a provider is not a guess to make.
        let mut named = message("c7", "bob", datetime!(2026-03-10 10:00 UTC), 64, &[]);
        if let Record::Message(sent) = &mut named.record {
            sent.model = ModelRef::new("anthropic", "gpt51-dz");
        }
        events.push(named);
        events.push(own_price("p3", "anthropic", "gpt51-dz"));
        events.push(own_price("p4", "anthropic", "GPT51-DZ"));
        events.push(own_price("p5", "anthropic", "gpt51-ptu"));
        events.push(own_price("p6", "anthropic", "gpt-shared"));
        events.push(own_price("p7", "openai", "gpt-shared"));
        events.push(provisioned("b1", march(), "40", &["gpt51-ptu"]));
        let state = fold(&events);
        let Some(Record::Bill(b1)) = events.last().map(|event| &event.record) else {
            panic!("no bill");
        };
        assert_eq!(
            state.priced_models_without_contract(b1).unwrap(),
            vec![ModelWithoutContract {
                model: "gpt51-dz".to_owned(),
                messages: 2,
                not_priced: 0,
                cost: usd("30"),
            }]
        );
        // The provisioned model keeps its own list.
        assert_eq!(
            state.fee_models_without_contract(b1).unwrap(),
            vec![ModelWithoutContract {
                model: "gpt51-ptu".to_owned(),
                messages: 1,
                not_priced: 0,
                cost: usd("80"),
            }]
        );
        // A bill of another provider names none of them; one with no fee
        // still names the on-demand model.
        let mut openai = b1.clone();
        openai.provider = "openai".to_owned();
        assert!(
            state
                .priced_models_without_contract(&openai)
                .unwrap()
                .is_empty()
        );
        let mut plain = b1.clone();
        plain.fee = None;
        plain.fee_models = Vec::new();
        let models: Vec<String> = state
            .priced_models_without_contract(&plain)
            .unwrap()
            .into_iter()
            .map(|found| found.model)
            .collect();
        assert_eq!(models, vec!["gpt51-dz".to_owned(), "gpt51-ptu".to_owned()]);
        let mut seats = b1.clone();
        seats.contract = Some(key("team"));
        assert!(
            state
                .priced_models_without_contract(&seats)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_provisioned_fee_skips_messages_of_other_models() {
        // The fee names no model, or one no message of the contract used:
        // on-demand messages of other models carry none of it.
        for models in [&[][..], &[""][..], &["arn:aws:bedrock:pm/abc"][..]] {
            let mut events = world(Some(flat(None, None)));
            events.push(provisioned("b1", march(), "40", models));
            let state = fold(&events);
            let shares = state.fee_shares().unwrap();
            assert_eq!(shares.len(), 1);
            let only = shares.first().unwrap();
            assert_eq!(only.by, FeeSplitBy::Unsplit);
            assert_eq!(only.tags, tags(&["contract=api"]));
            assert_eq!(only.amount, usd("40"));
            let Some(Record::Bill(b1)) = events.last().map(|event| &event.record) else {
                panic!("no bill");
            };
            assert_eq!(
                state.fee_base(b1).unwrap(),
                Some(Money::zero(Currency::USD))
            );
        }
        // A flat contract's fee ignores the names: it follows all of its
        // own messages.
        let mut events = world(Some(flat(None, None)));
        let mut seats = bill("b2", "team", march(), Some("20"));
        if let Record::Bill(bill) = &mut seats.record {
            bill.fee_models = vec!["other-model".to_owned()];
        }
        events.push(seats);
        assert_eq!(
            by(&fold(&events), "person", march()),
            vec![(some("tom"), usd("20"))]
        );
    }

    /// A March message on the api contract of another model, priced at
    /// 10 a million when `priced`.
    fn of_model(id: &str, model: &str, at: OffsetDateTime, millions: u64, sent: &[&str]) -> Event {
        let mut event = message(id, "mara", at, millions, sent);
        if let Record::Message(message) = &mut event.record {
            message.model = ModelRef::new("anthropic", model);
        }
        event
    }

    fn price_of(model: &str) -> Event {
        Event::new(
            &format!("p-{model}"),
            JANUARY,
            Record::PriceRow(PriceRow {
                provider: "anthropic".to_owned(),
                model: model.to_owned(),
                kind: TokenKind::INPUT,
                per_million: usd("10"),
                valid_from: date!(2026 - 01 - 01),
                source: PriceSource::Managed,
                contract: None,
                attribute: None,
            }),
        )
        .unwrap()
    }

    /// What `bill` pays of each line, by session, with `-` for none.
    fn paid_by(state: &State, bill: &Bill) -> Vec<(String, String)> {
        let pays = state.fee_pays(bill).unwrap().unwrap();
        state
            .lines()
            .iter()
            .map(|line| {
                let paid = pays.of(line).unwrap();
                (
                    line.session_id.as_str().to_owned(),
                    paid.map_or_else(
                        || "-".to_owned(),
                        |paid| paid.to_string().replace(" USD", ""),
                    ),
                )
            })
            .collect()
    }

    fn last_bill(events: &[Event]) -> Bill {
        let Some(Record::Bill(bill)) = events.last().map(|event| &event.record) else {
            panic!("no bill");
        };
        bill.clone()
    }

    #[test]
    fn a_fee_pays_its_provisioned_models_messages_whole() {
        // On the api contract in March: Mara's 30 and Tom's 10 on demand,
        // and 20 on the provisioned model the bill names. 150 billed, 100
        // of it the fee: 50 on demand, 10 more than the on-demand messages.
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(price_of("pt-arn"));
        let at = datetime!(2026-03-20 10:00 UTC);
        events.push(of_model("m5", "pt-arn", at, 2, &["contract=api"]));
        // Out of the range, or under another contract: not the bill's.
        let april = datetime!(2026-04-02 10:00 UTC);
        events.push(of_model("m6", "pt-arn", april, 1, &["contract=api"]));
        events.push(of_model("m7", "pt-arn", at, 1, &["contract=team"]));
        events.push(provisioned("b1", march(), "100", &["PT-ARN"]));
        let state = fold(&events);
        let bill = last_bill(&events);
        let check = state.reconcile(&bill).unwrap();
        assert_eq!(check.covered, Some(usd("20")));
        assert_eq!(check.unexplained, usd("10"));
        let paid = paid_by(&state, &bill);
        let of = |session: &str| {
            paid.iter()
                .find(|(id, _)| id == session)
                .map(|(_, paid)| paid.clone())
                .unwrap()
        };
        assert_eq!(of("m5"), "20.00");
        assert_eq!(of("m1"), "0.00");
        assert_eq!(of("m3"), "0.00");
        for outside in ["m2", "m4", "m6", "m7"] {
            assert_eq!(of(outside), "-", "{outside}");
        }
        // Cost less what the fee paid, with the fee and what no message
        // explains, is the bill: 60 - 20 + 100 + 10.

        // With 25 on demand, 15 of the 40 on-demand messages ran on the
        // capacity too: each carries its part of it by its cost.
        let mut events = events;
        events.pop();
        let mut short = provisioned("b2", march(), "100", &["pt-arn"]);
        if let Record::Bill(bill) = &mut short.record {
            bill.amount = usd("125");
        }
        events.push(short);
        let state = fold(&events);
        let bill = last_bill(&events);
        assert_eq!(state.reconcile(&bill).unwrap().covered, Some(usd("35")));
        let paid = paid_by(&state, &bill);
        let of = |session: &str| {
            paid.iter()
                .find(|(id, _)| id == session)
                .map(|(_, paid)| paid.clone())
                .unwrap()
        };
        assert_eq!(of("m1"), "11.25");
        assert_eq!(of("m3"), "3.75");
        assert_eq!(of("m5"), "20.00");
    }

    #[test]
    fn a_fee_pays_what_its_bill_did_not_charge_as_usage() {
        // The seat plan's 105: 100 of fee, 5 of extra usage of Tom's 10.
        let mut events = world(Some(flat(Some("100"), None)));
        let mut seats = bill("b1", "team", march(), None);
        if let Record::Bill(bill) = &mut seats.record {
            bill.amount = usd("105");
        }
        events.push(seats);
        let state = fold(&events);
        let paid = paid_by(&state, &last_bill(&events));
        assert!(paid.contains(&(some("m2"), some("5.00"))), "{paid:?}");
        assert!(paid.contains(&(some("m1"), some("-"))), "{paid:?}");
        // All the priced messages named, an unpriced one of another model
        // pays nothing and divides nothing.
        let mut events = world(Some(flat(None, None)));
        let at = datetime!(2026-03-20 10:00 UTC);
        events.push(of_model("m5", "unpriced", at, 1, &["contract=api"]));
        events.push(provisioned("b2", march(), "100", &["claude-sonnet-4-5"]));
        let state = fold(&events);
        let paid = paid_by(&state, &last_bill(&events));
        assert!(paid.contains(&(some("m5"), some("0.00"))), "{paid:?}");
        assert!(paid.contains(&(some("m1"), some("30.00"))), "{paid:?}");
        // A bill whose fee is not known pays nothing.
        let mut events = world(Some(flat(None, None)));
        events.push(bill("b3", "team", march(), None));
        let state = fold(&events);
        assert_eq!(state.fee_pays(&last_bill(&events)).unwrap(), None);
        let mut events = world(Some(flat(None, None)));
        events.push(bill("b4", "api", march(), None));
        let state = fold(&events);
        assert_eq!(state.fee_pays(&last_bill(&events)).unwrap(), None);
    }

    #[test]
    fn parts_always_add_up_to_the_fee() {
        let mut events = world(Some(flat(Some("100"), None)));
        events.push(message(
            "m5",
            "mara",
            datetime!(2026-03-03 10:00 UTC),
            4,
            &["project=shop", "contract=team"],
        ));
        events.push(message(
            "m6",
            "tom",
            datetime!(2026-03-04 10:00 UTC),
            1,
            &["contract=team"],
        ));
        events.push(bill("b1", "team", march(), Some("0.000000007")));
        events.push(bill("b2", "team", march(), Some("0.000000001")));
        let state = fold(&events);
        let parts = state.fee_shares().unwrap();
        let total = Money::sum(parts.iter().map(|share| share.amount), Currency::USD).unwrap();
        assert_eq!(total, usd("0.000000008"));
        // Weights 40, 10 and 10: 7 nanos go 5, 1, 1, and 1 nano to one
        // part only; parts of nothing are left out.
        assert_eq!(parts.len(), 4);
        assert!(parts.iter().all(|share| !share.amount.is_zero()));
        assert_eq!(FeeSplitBy::Usage.as_str(), "usage");
        assert_eq!(FeeSplitBy::Fixed.as_str(), "fixed");
        assert_eq!(FeeSplitBy::Unsplit.as_str(), "unsplit");
    }
}
