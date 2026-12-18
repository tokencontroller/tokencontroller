# Provisioned throughput fees reach reports

The month of `provisioned-month-with-usage-no-message-explains`, read as a report (ADR 0043). Kestrel Digital runs Claude Code on Bedrock in `eu-central-1` on provisioned throughput. Each Bedrock bill gives the provisioned throughput as `fee` 100.00 on the metered contract `aws_bedrock`. Mara's message on 2 December and Tom's on 20 December each cost 4.95.

A metered bill's own fee is spread like a seat plan's fee (ADR 0040): over the messages under its contract in the bill's range, by their cost, else in one part with only its contract.

| Bill | Days | Fee | Messages under `aws_bedrock` | Fee by person |
| --- | --- | --- | --- | --- |
| bn | November | 100.00 | none | 100.00 on no person (unsplit) |
| b1 | 1 to 15 December | 100.00 | Mara's 4.95 | Mara 100.00 |
| b2 | 16 to 31 December | 100.00 | Tom's 4.95 | Tom 100.00 |

December's cost is 9.90 and its fees 200.00, all on `aws_bedrock` by contract. The check of b2 is unchanged: the fee is never in what no message explains (4.05), so a report shows the two side by side and they add up to the bill with the cost of the messages under the contract.
