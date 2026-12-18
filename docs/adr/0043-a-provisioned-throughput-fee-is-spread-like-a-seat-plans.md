# A provisioned throughput fee is spread like a seat plan's

ADR 0032 made a cloud bill's provisioned throughput its `fee` on the provider's metered contract, and ADR 0038 checks it as fee plus on-demand usage. Reports, though, spread only flat contracts' fees (ADR 0033, ADR 0040) and showed only what no message explains beside the cost (ADR 0042). An EU enterprise buying Claude through Bedrock, Agent Platform and Foundry saw €2,452 of a €2,748 month in no report, so its finance team could not get from the report to the invoice.

- **A metered bill's own fee is spread as ADR 0040 spreads a seat plan's.** Over the tag sets of the lines under the bill's contract in its range, by their cost at the price table; with no such line, in one part with only its contract, unassigned. Only the bill's own `fee` counts; a metered contract's terms never give one.
- **It stands in the same column.** The cost report's `seat_fees` holds both; `seat_fee_plans` says which with `contract_kind` (`flat` or `metered`), and the web app calls the column "Fixed fees" when a provisioned fee is in it. By contract, fee, cost and what no message explains sit on the contract's row; they add up to the bill when the messages cost no more than the on-demand usage, and otherwise the check shows what the fee covered.

## Why

Provisioned throughput is a fixed fee for capacity, as a seat plan is a fixed fee for seats: the messages that ran under the contract are the work it paid for, which is the rule ADR 0040 already gives. Reusing it needs no record, no field on the bill and no new report figure, and the fee never enters the cost, so plans, deviations and checks stay as they were.

## Consequences

- Reports by client, person or team gain each provisioned fee on the people whose messages ran under that cloud contract that month.
- Which messages ran on the provisioned capacity is still not known (ADR 0038), so the fee follows all of the contract's messages, on demand or not.
- The golden case `provisioned-fees-reach-reports` holds a month with no messages and two with one each.
