# A provisioned month with usage no message explains

Kestrel Digital runs Claude Code on Bedrock in `eu-central-1` on provisioned throughput, and a nightly batch job on the same AWS account calls the model on demand without telemetry. Each Bedrock bill gives the provisioned throughput as `fee` 100.00 and the rest as on-demand usage. Mara's message on 2 December and Tom's on 20 December each cost 4.95 (1M input at 3.30, 0.1M output at 16.50). Every message gets the provider's only contract, `aws_bedrock`, by the fallback.

| Bill | Days | Fee | On-demand usage | Messages | Covered | No message explains | A message is wrong |
| --- | --- | --- | --- | --- | --- | --- | --- |
| bn | November | 100.00 | 3.00 (the rest of 103.00) | 0.00 | 0.00 | 3.00 | no |
| b1 | 1 to 15 December | 100.00 | 2.00 | 4.95 | 2.95 | 0.00 | no |
| b2 | 16 to 31 December | 100.00 | 9.00 | 4.95 | 0.00 | 4.05 | no |

November has no message at all: the 3.00 of on-demand usage is what no message explains, and nothing is covered. In the first half of December the message came to more than the on-demand usage, so 4.95 − 2.00 = 2.95 ran on the provisioned capacity. In the second half the batch job's 9.00 is more than the message's 4.95, so 4.05 is what no message explains. Before ADR 0035 bn and b2 said "a message is wrong", with covered −3.00 and −4.05. The contract stays metered on every check.
