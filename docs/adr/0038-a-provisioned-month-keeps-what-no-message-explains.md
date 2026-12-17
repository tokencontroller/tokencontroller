# A provisioned throughput month keeps what no message explains

ADR 0032 made a cloud bill's provisioned throughput its `fee` and checked the bill like a plan: fee plus extra usage, with the messages minus the extra usage as what the fee covered. An organization that sends telemetry for only part of its use (a batch job, another app on the same cloud account) then saw "a message is wrong" on every such bill, from the day it was uploaded and before any message had arrived, because the on-demand usage came to more than its messages. The card also said "flat" while the contract table said "metered".

- **The check of a metered bill with a fee nets on-demand usage against the messages.** Bill = fee + on-demand usage. When the messages come to more than the on-demand usage, the rest ran on the provisioned capacity and is what the fee covered. When they come to less, the rest of the on-demand usage is what no message explains, as on any metered bill, and nothing is covered. A message is wrong only when what no message explains is negative, which here means the fee and the on-demand usage add up to more than the bill.
- **The contract keeps its kind.** The check of such a bill is `metered`, the same word as the contract and the bill; screens add "fixed fee" beside it.
- **Checks show the reporting currency.** The check still runs in the core's currency, US dollars. Its figures are shown in the organization's reporting currency at the rate of the bill's last day, with the bill as invoiced beside it when the provider charged in another currency.

## Why

Which messages ran on provisioned capacity and which on demand is not in any export or telemetry we read, so the two can only be netted. Netting keeps the one rule of a metered bill: usage with no message behind it is a line on the bill, never an error. A finance team ticks a check against the invoice, so the check has to read in the currency it reports in and show the invoice's own figure.

## Consequences

- A provisioned month can hide a missing message behind capacity that also went unused; the check shows the fee, the on-demand usage, what was covered and what no message explains, so both are visible.
- No record, field or migration changes. Checks of provisioned bills recorded before read the new way at once.
