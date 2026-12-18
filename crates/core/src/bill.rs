//! Bills (source record 3) and the check (formulas 5 and 6).
//!
//! A bill has exactly one contract. Metered: `Bill(c, r) = C({contract: c},
//! r) + U`, `U ≥ 0`; `U < 0` means a message is wrong. Flat: `Bill(c, r) =
//! fee + X`, and `C({contract: c}, r) − X` is what the plan covered. Every
//! check also shows the messages of the same provider with no contract and
//! those whose contract came from the fallback, so a check cannot balance
//! by leaving messages out (ADR 0028).

use serde::{Deserialize, Serialize};

use crate::contract::ContractKind;
use crate::event::DateRange;
use crate::money::{Currency, Money, MoneyError};
use crate::tags::TagValue;

/// A provider's bill under one contract over a date range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bill {
    /// Who charged, such as `anthropic`. It is the contract's provider.
    pub provider: String,
    /// The contract the bill is for, such as `anthropic-api`. A bill
    /// without one goes to the provider's only contract of its kind,
    /// else to a contract named after the provider. A new key creates the
    /// contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<TagValue>,
    /// The kind of a contract this bill creates. Metered when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_kind: Option<ContractKind>,
    pub range: DateRange,
    /// What the provider charged under the contract in the range. For a
    /// flat contract, the fee plus extra usage.
    pub amount: Money,
    /// The fee part of a flat contract's bill, when the bill says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee: Option<Money>,
    /// The extra usage part of a flat contract's bill, when the bill says
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<Money>,
    /// The models or deployments a metered bill's own fee bought capacity
    /// for, as messages name them, such as a Bedrock provisioned model ARN
    /// or an Azure deployment (ADR 0043). The fee is spread over those
    /// messages only; with none named it stays unassigned. A flat
    /// contract's fee ignores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fee_models: Vec<String>,
}

impl Bill {
    /// A metered bill of a provider with no contract named, the way bills
    /// were sent before contracts.
    #[must_use]
    pub const fn of_provider(provider: String, range: DateRange, amount: Money) -> Self {
        Self {
            provider,
            contract: None,
            contract_kind: None,
            range,
            amount,
            fee: None,
            extra_usage: None,
            fee_models: Vec::new(),
        }
    }

    /// The currency the provider charges in.
    #[must_use]
    pub const fn currency(&self) -> Currency {
        self.amount.currency()
    }

    /// Whether the range is one whole calendar month, the period a flat
    /// contract's fee is for.
    #[must_use]
    pub fn is_full_month(&self) -> bool {
        let from = self.range.from;
        from.day() == 1
            && self.range.to.month() == from.month()
            && self.range.to.year() == from.year()
            && self.range.to.next_day().is_none_or(|next| next.day() == 1)
    }
}

/// One bill next to the messages with its contract: what they explain, and
/// beside it what a check could otherwise hide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reconciliation {
    pub contract: TagValue,
    pub kind: ContractKind,
    pub bill: Money,
    /// `C({contract: c}, r)`: the messages with the bill's contract in its
    /// range.
    pub messages: Money,
    /// Metered: `U = Bill − messages`, what no message explains. Flat: what
    /// the bill has besides its fee and extra usage, zero when the parts
    /// add up.
    pub unexplained: Money,
    /// Flat: the fee, from the bill or from the contract for a whole month.
    pub fee: Option<Money>,
    /// Flat: `X`, the extra usage, from the bill or as the bill less the
    /// fee.
    pub extra_usage: Option<Money>,
    /// Flat: `messages − X`, what the plan was worth, when the fee is
    /// known.
    pub covered: Option<Money>,
    /// Messages of the bill's provider in its range with no contract.
    pub same_provider_no_contract: Money,
    /// The part of `messages` whose contract came from the fallback.
    pub contract_from_fallback: Money,
}

impl Reconciliation {
    /// Metered: `messages` explain the bill up to `U`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] if the messages are priced in
    /// another currency than the bill, or [`MoneyError::Overflow`].
    pub fn metered(
        contract: TagValue,
        bill: Money,
        messages: Money,
        beside: (Money, Money),
    ) -> Result<Self, MoneyError> {
        let unexplained = bill.checked_sub(messages)?;
        Ok(Self {
            contract,
            kind: ContractKind::Metered,
            bill,
            messages,
            unexplained,
            fee: None,
            extra_usage: None,
            covered: None,
            same_provider_no_contract: beside.0,
            contract_from_fallback: beside.1,
        })
    }

    /// Flat: the bill is fee plus extra usage. Either part known gives the
    /// other as the rest of the bill; with neither known, nothing is
    /// guessed and nothing is covered.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] or [`MoneyError::Overflow`].
    pub fn flat(
        contract: TagValue,
        bill: Money,
        messages: Money,
        parts: (Option<Money>, Option<Money>),
        beside: (Money, Money),
    ) -> Result<Self, MoneyError> {
        let (fee, extra_usage) = match parts {
            (Some(fee), Some(extra)) => (Some(fee), Some(extra)),
            (Some(fee), None) => (Some(fee), Some(bill.checked_sub(fee)?)),
            (None, Some(extra)) => (Some(bill.checked_sub(extra)?), Some(extra)),
            (None, None) => (None, None),
        };
        let unexplained = match (fee, extra_usage) {
            (Some(fee), Some(extra)) => bill.checked_sub(fee)?.checked_sub(extra)?,
            _ => Money::zero(bill.currency()),
        };
        let covered = extra_usage
            .map(|extra| messages.checked_sub(extra))
            .transpose()?;
        Ok(Self {
            contract,
            kind: ContractKind::Flat,
            bill,
            messages,
            unexplained,
            fee,
            extra_usage,
            covered,
            same_provider_no_contract: beside.0,
            contract_from_fallback: beside.1,
        })
    }

    /// Metered with a fixed fee of its own, such as a cloud's provisioned
    /// throughput: the bill is the fee plus on-demand usage. `messages` is
    /// the cost of all the bill's messages and the part of it of the
    /// provisioned models the bill names (ADR 0043): those ran on the
    /// capacity, so the fee covered them and they never count against the
    /// on-demand usage. Of the other messages, those beyond the on-demand
    /// usage ran on the capacity too and are covered. When the other
    /// messages come to less than the on-demand usage, the rest is what no
    /// message explains, as on any metered bill: usage with no message
    /// behind it, such as a batch job or another app on the same account,
    /// is never "a message is wrong". With no model named, which messages
    /// ran on the capacity is not known, so the two are netted.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] or [`MoneyError::Overflow`].
    pub fn provisioned(
        contract: TagValue,
        bill: Money,
        messages: (Money, Money),
        parts: (Money, Option<Money>),
        beside: (Money, Money),
    ) -> Result<Self, MoneyError> {
        let (messages, provisioned) = messages;
        let (fee, extra) = parts;
        let extra = match extra {
            Some(extra) => extra,
            None => bill.checked_sub(fee)?,
        };
        let off = bill.checked_sub(fee)?.checked_sub(extra)?;
        let beyond = messages.checked_sub(provisioned)?.checked_sub(extra)?;
        let (beyond, short) = if beyond.nanos().is_negative() {
            (Money::zero(bill.currency()), beyond.checked_neg()?)
        } else {
            (beyond, Money::zero(bill.currency()))
        };
        let covered = provisioned.checked_add(beyond)?;
        Ok(Self {
            contract,
            kind: ContractKind::Metered,
            bill,
            messages,
            unexplained: off.checked_add(short)?,
            fee: Some(fee),
            extra_usage: Some(extra),
            covered: Some(covered),
            same_provider_no_contract: beside.0,
            contract_from_fallback: beside.1,
        })
    }

    /// Whether a message is wrong. Metered: `U < 0`, the messages come to
    /// more than the bill. Flat: the extra usage comes to more than every
    /// message under the plan, so a message is missing or wrong.
    #[must_use]
    pub fn a_message_is_wrong(&self) -> bool {
        match self.kind {
            ContractKind::Metered => self.unexplained.nanos().is_negative(),
            ContractKind::Flat => self
                .covered
                .is_some_and(|covered| covered.nanos().is_negative()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn usd(text: &str) -> Money {
        Money::parse(text, Currency::USD).unwrap()
    }

    fn march() -> DateRange {
        DateRange::new(date!(2026 - 03 - 01), date!(2026 - 03 - 31)).unwrap()
    }

    fn key() -> TagValue {
        TagValue::new("anthropic-api").unwrap()
    }

    fn zero() -> (Money, Money) {
        (usd("0"), usd("0"))
    }

    #[test]
    fn messages_plus_unexplained_equal_a_metered_bill() {
        let check = Reconciliation::metered(key(), usd("1000"), usd("950"), zero()).unwrap();
        assert_eq!(check.bill, usd("1000"));
        assert_eq!(check.messages, usd("950"));
        assert_eq!(check.unexplained, usd("50"));
        assert_eq!(check.kind, ContractKind::Metered);
        assert_eq!(check.covered, None);
        assert!(!check.a_message_is_wrong());
    }

    #[test]
    fn messages_above_a_metered_bill_mean_a_message_is_wrong() {
        let over = Reconciliation::metered(key(), usd("1000"), usd("1000.01"), zero()).unwrap();
        assert_eq!(over.unexplained, usd("-0.01"));
        assert!(over.a_message_is_wrong());
        let exact = Reconciliation::metered(key(), usd("1000"), usd("1000"), zero()).unwrap();
        assert_eq!(exact.unexplained, usd("0"));
        assert!(!exact.a_message_is_wrong());
        assert!(matches!(
            Reconciliation::metered(key(), usd("1"), Money::zero(Currency::EUR), zero()),
            Err(MoneyError::CurrencyMismatch { .. })
        ));
    }

    #[test]
    fn a_flat_bill_is_fee_plus_extra_usage_and_the_rest_is_covered() {
        let beside = (usd("70"), usd("5"));
        let both = Reconciliation::flat(
            key(),
            usd("250"),
            usd("1900"),
            (Some(usd("200")), Some(usd("50"))),
            beside,
        )
        .unwrap();
        assert_eq!(both.covered, Some(usd("1850")));
        assert_eq!(both.unexplained, usd("0"));
        assert_eq!(both.same_provider_no_contract, usd("70"));
        assert_eq!(both.contract_from_fallback, usd("5"));
        assert!(!both.a_message_is_wrong());
        let fee_only = Reconciliation::flat(
            key(),
            usd("250"),
            usd("1900"),
            (Some(usd("200")), None),
            beside,
        )
        .unwrap();
        assert_eq!(fee_only.extra_usage, Some(usd("50")));
        assert_eq!(fee_only.covered, Some(usd("1850")));
        let extra_only = Reconciliation::flat(
            key(),
            usd("250"),
            usd("1900"),
            (None, Some(usd("50"))),
            beside,
        )
        .unwrap();
        assert_eq!(extra_only.fee, Some(usd("200")));
        let neither =
            Reconciliation::flat(key(), usd("250"), usd("1900"), (None, None), beside).unwrap();
        assert_eq!(neither.fee, None);
        assert_eq!(neither.covered, None);
        assert_eq!(neither.unexplained, usd("0"));
        assert!(!neither.a_message_is_wrong());
        // Parts that do not add up to the bill leave the rest unexplained.
        let off = Reconciliation::flat(
            key(),
            usd("260"),
            usd("1900"),
            (Some(usd("200")), Some(usd("50"))),
            beside,
        )
        .unwrap();
        assert_eq!(off.unexplained, usd("10"));
        // Extra usage above every message under the plan: one is missing.
        let short = Reconciliation::flat(
            key(),
            usd("250"),
            usd("49.99"),
            (Some(usd("200")), None),
            beside,
        )
        .unwrap();
        assert_eq!(short.covered, Some(usd("-0.01")));
        assert!(short.a_message_is_wrong());
        let even = Reconciliation::flat(
            key(),
            usd("250"),
            usd("50"),
            (Some(usd("200")), None),
            beside,
        )
        .unwrap();
        assert!(!even.a_message_is_wrong());
    }

    #[test]
    fn provisioned_throughput_keeps_what_no_message_explains() {
        let beside = (usd("1"), usd("2"));
        let fee = usd("100");
        // Messages beyond the on-demand usage ran on the capacity.
        let ran = Reconciliation::provisioned(
            key(),
            usd("110"),
            (usd("25"), usd("0")),
            (fee, Some(usd("10"))),
            beside,
        )
        .unwrap();
        assert_eq!(ran.kind, ContractKind::Metered);
        assert_eq!(ran.covered, Some(usd("15")));
        assert_eq!(ran.unexplained, usd("0"));
        assert_eq!(ran.fee, Some(fee));
        assert_eq!(ran.extra_usage, Some(usd("10")));
        assert_eq!(ran.same_provider_no_contract, usd("1"));
        assert_eq!(ran.contract_from_fallback, usd("2"));
        assert!(!ran.a_message_is_wrong());
        // Exactly the on-demand usage: nothing covered, nothing left.
        let even = Reconciliation::provisioned(
            key(),
            usd("110"),
            (usd("10"), usd("0")),
            (fee, None),
            beside,
        )
        .unwrap();
        assert_eq!(even.extra_usage, Some(usd("10")));
        assert_eq!(even.covered, Some(usd("0")));
        assert_eq!(even.unexplained, usd("0"));
        // No message at all: the on-demand usage is unexplained, not wrong.
        let none = Reconciliation::provisioned(
            key(),
            usd("110"),
            (usd("0"), usd("0")),
            (fee, None),
            beside,
        )
        .unwrap();
        assert_eq!(none.covered, Some(usd("0")));
        assert_eq!(none.unexplained, usd("10"));
        assert!(!none.a_message_is_wrong());
        // Parts that do not add up to the bill add to what is unexplained.
        let off = Reconciliation::provisioned(
            key(),
            usd("112"),
            (usd("4"), usd("0")),
            (fee, Some(usd("10"))),
            beside,
        )
        .unwrap();
        assert_eq!(off.unexplained, usd("8"));
        let over = Reconciliation::provisioned(
            key(),
            usd("105"),
            (usd("40"), usd("0")),
            (fee, Some(usd("10"))),
            beside,
        )
        .unwrap();
        assert_eq!(over.unexplained, usd("-5"));
        assert_eq!(over.covered, Some(usd("30")));
        assert!(over.a_message_is_wrong());
    }

    #[test]
    fn messages_of_the_named_provisioned_models_are_covered_by_the_fee() {
        let beside = (usd("0"), usd("0"));
        let fee = usd("872");
        // 3.71 of messages, 0.33 of them of the provisioned model: only
        // 3.38 counts against 115 of on-demand usage.
        let check = Reconciliation::provisioned(
            key(),
            usd("987"),
            (usd("3.71"), usd("0.33")),
            (fee, Some(usd("115"))),
            beside,
        )
        .unwrap();
        assert_eq!(check.messages, usd("3.71"));
        assert_eq!(check.covered, Some(usd("0.33")));
        assert_eq!(check.unexplained, usd("111.62"));
        assert!(!check.a_message_is_wrong());
        // Other messages beyond the on-demand usage ran on the capacity too.
        let beyond = Reconciliation::provisioned(
            key(),
            usd("110"),
            (usd("30"), usd("5")),
            (usd("100"), Some(usd("10"))),
            beside,
        )
        .unwrap();
        assert_eq!(beyond.covered, Some(usd("20")));
        assert_eq!(beyond.unexplained, usd("0"));
    }

    #[test]
    fn a_bill_knows_a_whole_month() {
        let bill = Bill::of_provider("anthropic".to_owned(), march(), usd("1000"));
        assert!(bill.is_full_month());
        assert_eq!(bill.currency(), Currency::USD);
        let part = |from, to| {
            Bill::of_provider(
                "anthropic".to_owned(),
                DateRange::new(from, to).unwrap(),
                usd("1"),
            )
            .is_full_month()
        };
        assert!(!part(date!(2026 - 03 - 02), date!(2026 - 03 - 31)));
        assert!(!part(date!(2026 - 03 - 01), date!(2026 - 03 - 30)));
        assert!(!part(date!(2026 - 03 - 01), date!(2026 - 04 - 30)));
        assert!(!part(date!(2025 - 03 - 01), date!(2026 - 03 - 31)));
        assert!(part(date!(2026 - 02 - 01), date!(2026 - 02 - 28)));
        assert!(part(date!(2026 - 12 - 01), date!(2026 - 12 - 31)));
    }

    #[test]
    fn bills_read_from_json_without_a_contract() {
        let json = r#"{"provider": "anthropic", "range": {"from": "2026-03-01", "to": "2026-03-31"},
            "amount": {"nanos": 1000000000000, "currency": "USD"}}"#;
        let bill: Bill = serde_json::from_str(json).unwrap();
        assert_eq!(
            bill,
            Bill::of_provider("anthropic".to_owned(), march(), usd("1000"))
        );
        let again: Bill = serde_json::from_str(&serde_json::to_string(&bill).unwrap()).unwrap();
        assert_eq!(again, bill);
        let flat = Bill {
            contract: Some(key()),
            contract_kind: Some(ContractKind::Flat),
            fee: Some(usd("200")),
            extra_usage: Some(usd("50")),
            ..bill
        };
        let again: Bill = serde_json::from_str(&serde_json::to_string(&flat).unwrap()).unwrap();
        assert_eq!(again, flat);
    }
}
