# Provisioned throughput fees reach reports

The month of `provisioned-month-with-usage-no-message-explains`, read as a report (ADR 0043). Kestrel Digital runs Claude Code on Bedrock in `eu-central-1` on provisioned throughput. Each Bedrock bill gives the provisioned throughput as `fee` 100.00 on the metered contract `aws_bedrock`. Mara's message on 2 December and Tom's on 20 December each cost 4.95.

A metered bill's own fee is spread like a seat plan's fee (ADR 0040), but only over the messages of the models it was provisioned for (ADR 0043). These bills name none, and Mara's and Tom's messages went to the on-demand profile `eu.anthropic.…`, so each fee stays in one part with only its contract. `provisioned-fee-follows-its-model` holds a fee that names its model.

| Bill | Days | Fee | Messages of a provisioned model | Fee by person |
| --- | --- | --- | --- | --- |
| bn | November | 100.00 | none | 100.00 on no person (unsplit) |
| b1 | 1 to 15 December | 100.00 | none (Mara's 4.95 is on demand) | 100.00 on no person (unsplit) |
| b2 | 16 to 31 December | 100.00 | none (Tom's 4.95 is on demand) | 100.00 on no person (unsplit) |

December's cost is 9.90 and its fees 200.00, all on `aws_bedrock` by contract and on no person. Before ADR 0043 was extended, b1 went to Mara and b2 to Tom although neither message used the provisioned capacity. The check of b2 is unchanged: the fee is never in what no message explains (4.05), so a report shows the two side by side and they add up to the bill with the cost of the messages under the contract.
