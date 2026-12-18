# Bills reach reports beside the cost

ADR 0033 put seat plan fees beside the cost in reports, but only fees in the currency of the prices, and nothing of a pay-as-you-go bill with no usage behind it. An agency reporting in euros with a €360 Claude Team plan, a $180 ChatGPT Business plan and a $412 Console bill saw "No cost in this filter and range" for November by client and by contract, and €0.00 on the Overview above $984 of bills.

- **A fee in another currency is spread at its bill's rate.** The service gives the core the rate of each such bill to the prices' currency, of the bill's last day (`State::fee_shares_at`); a fee whose rate is not known yet is still left out.
- **What a bill has that no message explains stands beside the cost.** For each bill whose range starts in the report's range, the positive "no message explains" of its check is one part with only its contract, filtered and grouped like the seat fee parts: on the contract's row by contract, on the row with no value otherwise, left out by a filter on another tag. The cost report gains `unexplained_bills`, beside `total` and never in it.
- **The Overview shows what the month's bills came to** under the cost, when every check is in the report's currency.

## Why

Cost stays the cost of messages at the price table (ADR 0024), so every plan, deviation and check stays as it was. The money a report by client cannot place is exactly what the checks already compute, so showing it needs no new figure and no new record.

## Consequences

- A report grouped by any tag gains a row with no value whenever a bill in its range has an unexplained part, even when all cost is on values.
