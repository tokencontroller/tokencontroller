# Long prompts on each cloud

Mara calls Claude Sonnet 4.5 with 1,000,000 input and 100,000 output tokens on 10 March 2026, while its 1M context beta was open, once on each route. Over 200,000 prompt tokens Sonnet 4.5 cost twice the input price and 1.5 times the output price on the Claude API, on Claude in Microsoft Foundry (billed at the Claude API's rates), on Bedrock and on Vertex (Agent Platform); regional endpoints add 10 percent to both (ADR 0032, ADR 0037). Each route's own long prompt rows price its message.

| Message | Route | Rows | Cost |
| --- | --- | --- | --- |
| C1/1 | Claude API | `above_200k/claude-sonnet-4-5`: 6 and 22.50 | 6 + 2.25 = 8.25 |
| F1/1 | Foundry | `above_200k/claude-sonnet-4-5`: 6 and 22.50 | 8.25 |
| B1/1 | Bedrock global profile | `above_200k/global.…`: 6 and 22.50 | 8.25 |
| B2/1 | Bedrock `eu.` profile | `above_200k/eu.…`: 6.60 and 24.75 | 6.60 + 2.475 = 9.075 |
| V1/1 | Vertex, no region | `above_200k/claude-sonnet-4-5@20250929`: 6 and 22.50 | 8.25 |
| V2/1 | Vertex, `cloud.region=europe-west1` | `above_200k/regional/…`: 6.60 and 24.75 | 9.075 |
| F2/1 | Foundry, a prompt of exactly 200,000 | short rows: 3 and 15 | 0.60 + 1.50 = 2.10 |
| V3/1 | Vertex Haiku 4.5, `europe-west1`, 150,000 | `regional/claude-haiku-4-5`: 1.10 and 5.50, no long prompt price | 0.165 + 0.55 = 0.715 |

The month costs 53.965.
