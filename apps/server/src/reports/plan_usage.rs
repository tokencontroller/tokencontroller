//! Usage a plan's fee already pays (docs: Reports, what to invoice). A
//! message under a flat contract is priced at the price table, yet the
//! plan's bill charged its fee for it, not that price: only the bill's
//! extra usage is paid on top. So the money a row carries (`with_fees`)
//! counts such a message once, inside the fee, plus its part of the extra
//! usage; the rest of its cost is "paid by fees". Without that, a client
//! would carry both the list price of its plan usage and its share of the
//! fee, and the rows would add up to more than the bills.

use std::collections::{BTreeMap, BTreeSet};

use tokencontroller_core::price::date_of;
use tokencontroller_core::state::Line;
use tokencontroller_core::{ContractKind, DateRange, EventId, ExchangeRate, Money, TagValue};

use super::{Setup, agents, bill_in_fold, key_of};
use crate::error::ApiError;

/// A flat bill whose fee the report counts: its contract and range, and
/// how much of its messages' cost the bill charged as extra usage.
pub(super) struct PlanBill {
    contract: TagValue,
    range: DateRange,
    /// `X`, the extra usage, in nanos of the fold's currency.
    extra: u64,
    /// The cost of all the bill's messages, in nanos.
    messages: u64,
}

/// The flat bills whose fee is in the report: those with a fee share on a
/// day of the window, in the fold's currency.
///
/// # Errors
///
/// [`ApiError::Internal`] when a sum does not fit.
pub(super) fn plan_bills(
    setup: &Setup,
    rates: &BTreeMap<EventId, ExchangeRate>,
) -> Result<Vec<PlanBill>, ApiError> {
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
        let check = setup.fold.reconcile(&in_fold).map_err(internal)?;
        if check.kind != ContractKind::Flat {
            continue;
        }
        let nanos = |money: Money| u64::try_from(money.nanos()).unwrap_or(0);
        bills.push(PlanBill {
            contract: check.contract,
            range: bill.value.range,
            extra: check.extra_usage.map_or(0, nanos),
            messages: nanos(check.messages),
        });
    }
    Ok(bills)
}

/// The part of each row's cost that the fees of `bills` pay, by the
/// report's grouping, and its total: the cost of each message on a plan
/// with a bill in the report, less its part of that bill's extra usage.
///
/// # Errors
///
/// [`ApiError::Internal`] when a sum does not fit.
pub(super) fn paid_by_fees(
    setup: &Setup,
    lines: &[&Line],
    bills: &[PlanBill],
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

/// What a plan's fee pays of one message: `None` for a message on no plan
/// or with no bill of its plan in the report.
fn paid_of(
    line: &Line,
    bills: &[PlanBill],
) -> Result<Option<Money>, tokencontroller_core::MoneyError> {
    if !line.on_a_plan {
        return Ok(None);
    }
    let Some(contract) = line.contract() else {
        return Ok(None);
    };
    let day = date_of(line.at);
    let Some(bill) = bills
        .iter()
        .find(|bill| bill.contract == *contract && bill.range.contains(day))
    else {
        return Ok(None);
    };
    if bill.messages == 0 {
        return Ok(Some(line.amount));
    }
    let extra = line.amount.checked_mul_ratio(bill.extra, bill.messages)?;
    line.amount.checked_sub(extra).map(Some)
}
