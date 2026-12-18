# A provisioned throughput fee follows the model it was bought for

Kestrel Digital runs Claude Code on Bedrock in `eu-central-1` and has bought provisioned throughput for Claude Sonnet 4.5. Calls that go to the provisioned model name its ARN, `arn:aws:bedrock:eu-central-1:111122223333:provisioned-model/kd-sonnet`, which the organization prices as a model (3 input, 15 output a million). The same people also call the on-demand profile `eu.anthropic.claude-sonnet-4-5-20250929-v1:0`. On Azure the organization holds a GPT PTU deployment, `kd-gpt-ptu`, which no one sent telemetry for in December, and Nadia made one Claude call on Foundry.

A metered bill's own fee is spread only over the messages of the models or deployments it names (`fee_models`, ADR 0043); with none of them in the range it stays in one part with only its contract.

| Message | Person | Model | Cost |
| --- | --- | --- | --- |
| m1 | Mara | Bedrock provisioned ARN, 1M in, 100k out | 4.50 |
| m2 | Tom | Bedrock provisioned ARN, 500k in | 1.50 |
| m3 | Tom | Bedrock `eu.` on demand, 1M in | 3.30 |
| m4 | Nadia | Foundry `claude-sonnet-4-5`, 1M in | 3.00 |

December's cost is 12.30: Mara 4.50, Nadia 3.00, Tom 4.80.

| Bill | Fee | Named for | Base | Fee by person |
| --- | --- | --- | --- | --- |
| bb (`aws_bedrock`) | 365.00 | the ARN | m1 and m2, 6.00 | Mara 273.75 (4.50 of 6.00), Tom 91.25 |
| ba (`azure_foundry`) | 1380.00 | `kd-gpt-ptu` | nothing | 1380.00 on no person (unsplit) |

Tom's on-demand 3.30 carries none of the Bedrock fee, and Nadia's Claude call carries none of the GPT PTU, so a filter on Nadia finds no fee part. Before this case the same month put the whole 1380.00 on Nadia and spread the 365.00 over all three Bedrock messages.
