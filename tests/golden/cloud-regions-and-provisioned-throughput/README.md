# Cloud regions and provisioned throughput

Kestrel Digital runs Claude Code on Vertex and Bedrock and Codex on Azure, all in November 2026. The case pins three things a cloud-only organization hits: regional prices, names a cloud gives a model, and provisioned throughput on the bill.

**Regions.** The table has the global and the regional price of each model, the regional row named with the region in front.

| Message | Who | Model | Region sent | Counts | Priced at | Cost |
| --- | --- | --- | --- | --- | --- | --- |
| V1 | Mara | Vertex `claude-sonnet-4-5@20250929` | `europe-west1` | 1M in, 0.1M out | `regional/…`: 3.3 and 16.5 | 3.30 + 1.65 = 4.95 |
| V2 | Tom | the same | `global` | 1M in, 0.1M out | the model's own: 3 and 15 | 3.00 + 1.50 = 4.50 |
| A1 | Mara | Azure `gpt-5.1` | `eu` (EU data zone) | 2M in, 0.1M out | `eu/gpt-5.1`: 1.375 and 11 | 2.75 + 1.10 = 3.85 |
| A2 | Tom | the same | none | 2M in, 0.1M out | the model's own: 1.25 and 10 | 2.50 + 1.00 = 3.50 |
| B1 | Mara | Bedrock `eu.anthropic.claude-sonnet-4-5-20250929-v1:0` | `eu-central-1` | 1M in, 0.1M out | the `eu.` profile's own row: 3.3 and 16.5 (no row for the region in front) | 4.95 |

The Vertex bill of 9.45 and the Azure bill of 7.35 are explained to the cent: with the global price they would be 0.45 and 0.35 short.

**Names a cloud gives a model.** Bedrock application inference profile `…/kd7shop` (B2) and provisioned model `…/kd7pt` (B3) are not model names. An org manager priced both as the `eu.` Sonnet profile, which wrote the organization's rows p13 to p16 with its prices: each costs 4.95. Profile `…/kd7new` (B4) has no rows yet and is not priced yet.

**Provisioned throughput.** The Bedrock bill is 109.90: 100.00 of provisioned throughput and 9.90 of on-demand usage, so the bill gives `fee` 100 and `extra_usage` 9.90 on the provider's metered contract. It is checked as fee plus on-demand usage and stays metered (ADR 0038): unexplained 0.00, messages 14.85 (B1, B2, B3), and 14.85 − 9.90 = 4.95 is what the provisioned throughput covered (B3). Without the fee the check would show 95.05 that no message explains.

Every message gets its provider's only contract by the fallback, so the fallback line equals the messages in each check.
