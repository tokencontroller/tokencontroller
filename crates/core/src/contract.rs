//! Contracts: one thing a provider charges you under, metered or flat
//! (ADR 0028).
//!
//! A contract is a value of the built-in tag name `contract`. It goes on
//! both tracks: a bill has exactly one contract, and a message gets at most
//! one, set on the whole message before it is priced. The check compares a
//! bill with the messages that carry the same contract.

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::money::Money;
use crate::split::SplitTarget;
use crate::tags::{TagName, TagValue};

/// How a provider charges under a contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractKind {
    /// Paid per token: the bill should equal the cost of its messages.
    Metered,
    /// A fixed fee, such as a seat plan, plus any extra usage. Cost under
    /// it is marked "on a plan".
    Flat,
}

impl ContractKind {
    /// The kind as reports write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Metered => "metered",
            Self::Flat => "flat",
        }
    }
}

/// What a contract holds besides its key: its provider, its kind and, when
/// flat, the fee per month. Prices of its own are price rows that name the
/// contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractTerms {
    /// The provider that charges under the contract, spelled as bills
    /// spell it, such as `anthropic`. A message under the contract has this
    /// provider, whatever the sender reported.
    pub provider: String,
    pub kind: ContractKind,
    /// The fee per calendar month of a flat contract, when known.
    #[serde(default)]
    pub fee: Option<Money>,
    /// Fixed shares of a flat contract's fee, set by hand. Without them the
    /// fee is spread by each tag set's share of the month's usage
    /// (ADR 0033).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_shares: Option<FeeShares>,
    /// Whether the fee follows all priced usage in the bill's range, of
    /// any contract, instead of the plan's own messages: the choice for a
    /// chat-only plan, whose seats send no messages the service sees
    /// (ADR 0040). Fixed shares win over it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fee_follows_all_usage: bool,
}

/// Fixed shares of a flat contract's fee over the values of one tag name,
/// such as client `acme` 60 and `globex` 40, and a share on no value, such
/// as 30 for internal work on no client. The percents add up to 100; the
/// fee is divided in proportion to them, so parts always add up to the fee.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeShares {
    /// The tag name the shares are on, such as `client`.
    pub by: TagName,
    /// Each value's percent of the fee.
    pub percents: BTreeMap<TagValue, u8>,
    /// The percent of the fee on no value of `by`, such as internal work
    /// on no client: reports show it on the row without a value.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unassigned: u8,
}

/// Whether a percent is zero, so a share on no value is left out when
/// written.
fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl FeeShares {
    /// Whether the percents add up to exactly 100.
    #[must_use]
    pub fn add_up(&self) -> bool {
        self.percents
            .values()
            .chain(std::iter::once(&self.unassigned))
            .map(|percent| u32::from(*percent))
            .sum::<u32>()
            == 100
    }
}

impl ContractTerms {
    /// Metered terms for a provider.
    #[must_use]
    pub fn metered(provider: &str) -> Self {
        Self {
            provider: provider.to_owned(),
            kind: ContractKind::Metered,
            fee: None,
            fee_shares: None,
            fee_follows_all_usage: false,
        }
    }
}

/// Sets the contract of every message of a session, or of one message, by
/// hand. One on a message wins over one on its session. A later one on the
/// same target supersedes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractAssignment {
    pub target: SplitTarget,
    pub contract: TagValue,
}

/// How a message got its contract, in the order the steps are tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractBy {
    /// Someone set it on the message or its session.
    Hand,
    /// The sender sent a `contract` signal with the message.
    Sender,
    /// A rule matched a signal, such as how the agent was signed in.
    Rule,
    /// Every split part's project brings the same contract.
    ProjectDefault,
    /// The message's provider has exactly one contract.
    Fallback,
}

impl ContractBy {
    /// The step as reports write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hand => "hand",
            Self::Sender => "sender",
            Self::Rule => "rule",
            Self::ProjectDefault => "project default",
            Self::Fallback => "fallback",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::SessionId;
    use crate::money::Currency;

    #[test]
    fn kinds_and_steps_are_written_in_plain_words() {
        assert_eq!(ContractKind::Metered.as_str(), "metered");
        assert_eq!(ContractKind::Flat.as_str(), "flat");
        let steps: Vec<&str> = [
            ContractBy::Hand,
            ContractBy::Sender,
            ContractBy::Rule,
            ContractBy::ProjectDefault,
            ContractBy::Fallback,
        ]
        .iter()
        .map(|by| by.as_str())
        .collect();
        assert_eq!(
            steps,
            vec!["hand", "sender", "rule", "project default", "fallback"]
        );
        assert_eq!(
            serde_json::to_string(&ContractBy::ProjectDefault).unwrap(),
            r#""project_default""#
        );
    }

    #[test]
    fn terms_read_and_write_as_json() {
        let metered = ContractTerms::metered("anthropic");
        assert_eq!(metered.kind, ContractKind::Metered);
        assert_eq!(metered.fee, None);
        let read: ContractTerms =
            serde_json::from_str(r#"{"provider": "anthropic", "kind": "metered"}"#).unwrap();
        assert_eq!(read, metered);
        let flat = ContractTerms {
            provider: "anthropic".to_owned(),
            kind: ContractKind::Flat,
            fee: Some(Money::parse("150", Currency::USD).unwrap()),
            fee_shares: None,
            fee_follows_all_usage: false,
        };
        let written = serde_json::to_string(&flat).unwrap();
        assert!(!written.contains("fee_follows_all_usage"));
        let again: ContractTerms = serde_json::from_str(&written).unwrap();
        assert_eq!(again, flat);
        let chat = ContractTerms {
            fee_follows_all_usage: true,
            ..flat
        };
        let written = serde_json::to_string(&chat).unwrap();
        assert!(written.contains(r#""fee_follows_all_usage":true"#));
        let again: ContractTerms = serde_json::from_str(&written).unwrap();
        assert_eq!(again, chat);
        let assignment = ContractAssignment {
            target: SplitTarget::Session(SessionId::new("s1").unwrap()),
            contract: TagValue::new("claude-team").unwrap(),
        };
        assert_eq!(
            serde_json::to_string(&assignment).unwrap(),
            r#"{"target":{"session":"s1"},"contract":"claude-team"}"#
        );
    }

    #[test]
    fn fixed_fee_shares_add_up_to_a_hundred() {
        let shares = |percents: &[(&str, u8)]| FeeShares {
            by: TagName::client(),
            percents: percents
                .iter()
                .map(|(key, percent)| (TagValue::new(key).unwrap(), *percent))
                .collect(),
            unassigned: 0,
        };
        assert!(shares(&[("acme", 60), ("globex", 40)]).add_up());
        assert!(shares(&[("acme", 100)]).add_up());
        assert!(!shares(&[("acme", 60), ("globex", 39)]).add_up());
        assert!(!shares(&[("acme", 60), ("globex", 41)]).add_up());
        assert!(!shares(&[]).add_up());
        let terms = ContractTerms {
            fee_shares: Some(shares(&[("acme", 25), ("globex", 75)])),
            ..ContractTerms::metered("openai")
        };
        let text = serde_json::to_string(&terms).unwrap();
        assert!(
            text.contains(r#""fee_shares":{"by":"client","percents":{"acme":25,"globex":75}}"#)
        );
        assert_eq!(serde_json::from_str::<ContractTerms>(&text).unwrap(), terms);
        assert!(
            !serde_json::to_string(&ContractTerms::metered("openai"))
                .unwrap()
                .contains("fee_shares")
        );
    }

    #[test]
    fn a_share_on_no_value_counts_toward_the_hundred() {
        let internal = |unassigned: u8| FeeShares {
            by: TagName::client(),
            percents: [(TagValue::new("acme").unwrap(), 70)].into_iter().collect(),
            unassigned,
        };
        assert!(internal(30).add_up());
        assert!(!internal(29).add_up());
        assert!(!internal(31).add_up());
        let only = FeeShares {
            percents: BTreeMap::new(),
            ..internal(100)
        };
        assert!(only.add_up());
        let text = serde_json::to_string(&internal(30)).unwrap();
        assert_eq!(
            text,
            r#"{"by":"client","percents":{"acme":70},"unassigned":30}"#
        );
        assert_eq!(
            serde_json::from_str::<FeeShares>(&text).unwrap(),
            internal(30)
        );
        // Written before the share on no value existed: none.
        let old: FeeShares =
            serde_json::from_str(r#"{"by":"client","percents":{"acme":100}}"#).unwrap();
        assert_eq!(old.unassigned, 0);
    }
}
