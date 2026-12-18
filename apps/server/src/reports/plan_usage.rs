//! Usage a fixed fee already pays (docs: Reports, what to invoice). A
//! message under a flat contract is priced at the price table, yet the
//! plan's bill charged its fee for it, not that price: only the bill's
//! extra usage is paid on top. A message of a provisioned model a cloud
//! bill names ran on capacity its fee paid for (ADR 0043). So the money a
//! row carries (`with_fees`) counts such a message once, inside the fee,
//! plus its part of what the bill charged as usage; the rest of its cost
//! is "paid by fees". Without that, a client would carry both the list
//! price of that usage and its share of the fee, and the rows would add up
//! to more than the bills. The core says what each bill's fee pays
//! ([`tokencontroller_core::FeePays`]).

use std::collections::{BTreeMap, BTreeSet};

use tokencontroller_core::state::Line;
use tokencontroller_core::{EventId, ExchangeRate, FeePays, Money};

use super::{Setup, agents, bill_in_fold, key_of};
use crate::error::ApiError;

/// The bills whose fee the report counts, as what each fee pays: those
/// with a fee share on a day of the window, in the fold's currency.
///
/// # Errors
///
/// [`ApiError::Internal`] when a sum does not fit.
pub(super) fn fee_bills(
    setup: &Setup,
    rates: &BTreeMap<EventId, ExchangeRate>,
) -> Result<Vec<FeePays>, ApiError> {
    let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let counted: BTreeSet<EventId> = setup
        .fold
        .fee_shares_at(rates)
        .map_err(internal)?
        .into_iter()
        .filter(|share| setup.window.contains(share.on))
        .map(|share| share.bill)
        .collect();
    let mut bills = Vec::new();
    for bill in setup.fold.bills() {
        if !counted.contains(&bill.id) {
            continue;
        }
        let Some(in_fold) = bill_in_fold(setup, bill, rates)? else {
            continue;
        };
        if let Some(pays) = setup.fold.fee_pays(&in_fold).map_err(internal)? {
            bills.push(pays);
        }
    }
    Ok(bills)
}

/// The part of each row's cost that the fees of `bills` pay, by the
/// report's grouping, and its total.
///
/// # Errors
///
/// [`ApiError::Internal`] when a sum does not fit.
pub(super) fn paid_by_fees(
    setup: &Setup,
    lines: &[&Line],
    bills: &[FeePays],
) -> Result<(BTreeMap<Option<String>, Money>, Money), ApiError> {
    let internal = |error: tokencontroller_core::MoneyError| ApiError::Internal(error.into());
    let agents = agents(&setup.fold);
    let mut by_key: BTreeMap<Option<String>, Money> = BTreeMap::new();
    let mut total = Money::zero(setup.fold.currency());
    for line in lines {
        let Some(paid) = paid_of(line, bills).map_err(internal)? else {
            continue;
        };
        let key = setup
            .grouping
            .as_ref()
            .and_then(|grouping| key_of(line, grouping, &agents));
        let sum = by_key
            .entry(key)
            .or_insert_with(|| Money::zero(setup.fold.currency()));
        *sum = sum.checked_add(paid).map_err(internal)?;
        total = total.checked_add(paid).map_err(internal)?;
    }
    Ok((by_key, total))
}

/// What a fee pays of one message: from the first bill whose contract and
/// range hold it, `None` when none does.
fn paid_of(
    line: &Line,
    bills: &[FeePays],
) -> Result<Option<Money>, tokencontroller_core::MoneyError> {
    for bill in bills {
        if let Some(paid) = bill.of(line)? {
            return Ok(Some(paid));
        }
    }
    Ok(None)
}
