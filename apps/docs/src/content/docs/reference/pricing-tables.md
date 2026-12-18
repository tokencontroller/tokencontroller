---
title: "Price tables"
description: "Rows of provider, model, token kind, price per million and valid from; which row counts, regional prices, names a cloud gives a model, the managed table from LiteLLM's price list, an organization's rows, a contract's own prices, the file for self-hosting, and when a message is not priced yet."
---

The price table is the only cost basis: cost is token counts by kind times the row valid on the message's day. [Price table](/account/price-table) says how to set it up; this page is the lookup.

## Rows {#rows}

| Column | Meaning |
| --- | --- |
| `provider` | Who charges: `anthropic`, `openai`, `google`, `aws_bedrock`, `gcp_vertex`, `azure_foundry`, `github`, `cursor` or `other`. |
| `model` | The model name as the agent harness reports it, without a provider in front. A regional price has the region in front, such as `eu/gpt-5.1`; see [Regions](#regions). A service tier's price has the tier in front of that, such as `batch/us/claude-sonnet-5`; see [Service tiers](#tiers). A price for prompts over a number of tokens has the threshold in front of all that, such as `above_100k/claude-haiku-5-5`; see [Long prompts](#long-prompts). |
| `kind` | A [token kind](/reference/data-model#token-kinds), such as `input`, `output`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `cache_write_30m`, `cache_write_12h` or `web_search`. |
| `price_per_million` | US dollars per million tokens, as a decimal string. |
| `valid_from` | The first day the price applies. |
| `contract` | Optional: the contract whose own price this is. The row counts only for that contract's messages, and its provider must be the contract's. |

## Which row counts {#which}

For each kind of a message, among the rows for its provider and model that are valid on its day, as of the report's date:

1. The row of the message's contract, if it has one.
2. Else the organization's own row.
3. Else the managed row.

Among rows of the same step, a row for the message's [region](#regions) wins over the model's own row, then the latest `valid_from` wins. A `cache_write` count with no row of its own takes the `cache_write_5m` price, and the other way round.

The provider is the contract's provider when the message has a contract, else the one the sender reported. It is never guessed from the model's name. A message with no provider is priced when every provider in the table charges the same for its model.

## Where rows come from {#source}

| Source | Rows |
| --- | --- |
| The managed table | Built into every edition: [LiteLLM's price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) (MIT licence), with our own rows on top. Managed rows cannot be reversed. |
| A file | A self-hosted instance may read a CSV with the first five columns above; see [Configuration](/self-hosting/configuration#price-table). Its rows count as managed rows and replace a built-in row with the same provider, model, kind and valid-from date. |
| The organization | Rows an org manager adds, for a model the managed table lacks or a price you negotiated. Each is an event in the log: never edited, and a wrong one is reversed. |
| A contract | An organization's row with a `contract`, for a contract with prices of its own. |

## Regions {#regions}

Clouds charge more in some regions than in others: a regional or multi-region endpoint of Google Cloud's Agent Platform (formerly Vertex AI), such as `europe-west1` or `eu`, costs 10 percent more than the global endpoint, and so does an Azure Data Zone deployment in the EU or the US. A message says where it ran with the signal `cloud.region`: a [telemetry resource attribute](/collect/telemetry#regions) or a [token entry signal](/reference/token-entry). Without it, a message is priced at the model's own row, the global price.

For a message in region _r_, each token kind takes the first of these that has a row, under the rules [above](#which):

| Model name | Rows | Example |
| --- | --- | --- |
| `r/model` | A price for that region or data zone | `eu/gpt-5.1` on `azure_foundry` for `cloud.region=eu`; `us-gov-east-1/anthropic.claude-sonnet-4-5-20250929-v1:0` on `aws_bedrock` |
| `regional/model` | One price for every region but `global` | `regional/claude-sonnet-4-5@20250929` on `gcp_vertex` for `cloud.region=europe-west1` |
| `model` | The model's own price | `claude-sonnet-4-5@20250929` |

`cloud.region=global`, or none, takes the model's own row. A row you entered by hand for the model still wins over a managed row for its region, as your row wins over ours. Bedrock's cross-region inference profiles, such as `eu.anthropic.claude-sonnet-4-5-20250929-v1:0`, carry their price in the model name and need no region.

## Names a cloud gives a model {#names}

Some clouds report a name of yours instead of the model: a Bedrock application inference profile or provisioned model ARN, such as `arn:aws:bedrock:eu-central-1:111122223333:application-inference-profile/kd7shop`, or an Azure deployment name. Such a message is not priced yet until the name has rows. An org manager prices the name as the model it serves, under the same provider ([how](/account/price-table#names)): that adds rows of the organization's own for the name, with every price the model has had. They are ordinary rows, so a later price change of the model does not move them.

### The managed table {#litellm}

The managed table is two files in the [public repository](https://github.com/tokencontroller/tokencontroller/tree/main/prices), built into the service:

- `prices/litellm.csv`: LiteLLM's prices, read from one LiteLLM commit (named in `prices/litellm-commit`) and refreshed every week. A price LiteLLM changes becomes a new row valid from the day we read it, so earlier figures keep the earlier price. A model LiteLLM drops keeps its rows. A model seen for the first time is valid from 2025-01-01.
- `prices/overrides.csv`: our own rows. For its provider, model and kind, our row replaces every LiteLLM row. If LiteLLM ever stops keeping its list, this file carries the table on its own.

Only text models (LiteLLM's modes `chat`, `responses` and `completion`) with an input and an output price are taken, under these providers. A LiteLLM provider not in this table is left out; the provider is never guessed.

| LiteLLM provider | Provider here |
| --- | --- |
| `anthropic` | `anthropic` |
| `openai` | `openai` |
| `gemini` | `google` |
| `vertex_ai`, `vertex_ai-anthropic_models`, `vertex_ai-language-models`, `vertex_ai-mistral_models` | `gcp_vertex` |
| `bedrock`, `bedrock_converse` | `aws_bedrock` |
| `azure`, `azure_ai` | `azure_foundry` |
| `github_copilot` | `github` |

The model is LiteLLM's name without its provider prefix, such as `claude-sonnet-4-5@20250929` for `vertex_ai/claude-sonnet-4-5@20250929`. A regional entry keeps its region in front: Azure's EU and US data zones (`azure/eu/gpt-5.1` becomes `eu/gpt-5.1`) and Bedrock's AWS regions (`bedrock/eu-central-1/…` becomes `eu-central-1/…`). Other names that still hold a `/` (publishers, commitment terms, fine-tuned entries) are left out, and so is a name two LiteLLM entries price differently.

LiteLLM's regional multipliers give rows of their own, every token price times the multiplier:

| LiteLLM field | Rows |
| --- | --- |
| `regional_endpoint_uplift_multiplier` on an Agent Platform model | `regional/model` on `gcp_vertex` |
| `regional_processing_uplift_multiplier_eu`, `_us` on an OpenAI model | `eu/model` and `us/model` on `openai`, for data residency |
| `provider_specific_entry.us` on an Anthropic model | `us/model` on `anthropic`, for US-only inference |

LiteLLM's tier prices give rows with the tier in front, and each tier also gets the regional rows above:

| LiteLLM field | Rows |
| --- | --- |
| `…_batches` | `batch/model`. On Anthropic, a kind LiteLLM gives no batch price for is half the standard price, as Anthropic's Batch API halves every price. |
| `…_flex` | `flex/model` |
| `…_priority` | `fast/model`: OpenAI renamed Priority processing to Fast mode |
| `…_ultrafast` | `ultrafast/model` |
| `provider_specific_entry.fast` on an Anthropic model | `fast/model`, every token price times the multiplier |
| None: OpenAI's background completion windows | `2h/model` and `8h/model` on `openai`, every token price times 0.7 and 0.6, for the models OpenAI offers discounted windows on (GPT-6.3 Astra, GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Terra, GPT-6 Luna). LiteLLM lists no price for them; OpenAI's [pricing page](https://developers.openai.com/api/docs/pricing) gives them as 30 and 40 percent below Standard. |

LiteLLM's prices for long prompts, such as `input_cost_per_token_above_200k_tokens` or `…_above_100k_tokens_batches`, give rows with the threshold in front of every name above: `above_200k/model`, `above_100k/batch/model`, `above_100k/us/model`. See [Long prompts](#long-prompts).

A web search costs the same in every region and tier: its row is copied to each of these names.

| LiteLLM field | Token kind |
| --- | --- |
| `input_cost_per_token` | `input` |
| `output_cost_per_token` | `output` |
| `cache_read_input_token_cost` | `cache_read` |
| `cache_creation_input_token_cost` | `cache_write`; where LiteLLM has none, the input price, as those providers bill cache writes as input |
| `cache_creation_input_token_cost_above_1hr` | `cache_write_1h` |
| `cache_creation_input_token_cost_above_12hr` | `cache_write_12h`; the model's `cache_creation_input_token_cost` is then also its `cache_write_30m`, OpenAI's default cache length |
| `search_context_cost_per_query`, medium size | `web_search`, the price of one search times a million. Where two entries of one model differ, the model gets no search price; its token prices stay. |

LiteLLM gives prices per token; the table holds them per million tokens. A price of zero is left out, so a model LiteLLM lists without a real price stays not priced yet instead of costing nothing.

## Service tiers {#tiers}

A provider charges another price for the same model on another service tier: Anthropic's and OpenAI's Batch API cost half, OpenAI's Flex processing too, and fast mode more. A message says its tier with the signal `service_tier`; Anthropic's usage object sets it on its own (see [Service tiers and regions](/collect/token-entries#tiers)). For a message of tier _t_ in region _r_, each token kind takes the first of `t/r/model`, `t/regional/model` and `t/model` that has a row, under the rules [above](#which).

A tier never falls back to the standard price: a message of a tier with no row for its model is [not priced yet](#unknown). `standard`, `standard_only`, `default`, `auto`, `on_demand`, `scale` (a commitment, not a token price) and `soonest` are the standard tier and take the model's own rows; `priority` is read as `fast`. OpenAI's background completion window, the signal `completion_window` (`2h` or `8h`), is the tier of a call on a standard tier: `8h/gpt-6.2-sol`. To price a tier yourself, add rows with the tier in front of the model, such as `batch/claude-sonnet-5`.

## Long prompts {#long-prompts}

Some models cost more per token when one call's prompt is long. Claude Haiku 5.5 costs 0.10 and 0.50 per million input and output tokens for a prompt up to 100,000 tokens and 0.50 and 2.50 over it; Gemini 2.5 Pro and several OpenAI and Bedrock models have such prices over 200,000 or 272,000 tokens. The table holds them with the threshold in front of the model: `above_100k/claude-haiku-5-5`.

The prompt of a message is its `input`, `cache_read` and cache write tokens (`cache_write`, `cache_write_5m`, `cache_write_1h` and the like) together; output does not count. When that is over a threshold the table has rows for, each token kind takes the long prompt's row first, under the same tier and region names (`above_100k/batch/model`), else the model's own. Over two thresholds, the higher one wins. Exactly at the threshold is not over it.

Each message is priced on its own, as the provider bills each request on its own. A token entry without `messages` stands for one call with its totals, so send one message per call when calls can be long. To price long prompts yourself, add rows with the threshold in front, such as `above_200k/my-model`.

Each cloud prices a long prompt at its own rows, with its regional price on top where it has one. Claude Sonnet 4.5 and Sonnet 4 had a 1M context window in beta until 30 April 2026; a prompt over 200,000 tokens cost twice the input price and 1.5 times the output price:

| Route | Rows for a prompt over 200,000 | Input, output per million |
| --- | --- | --- |
| Claude API, Claude in Microsoft Foundry | `above_200k/claude-sonnet-4-5` | 6.00, 22.50 |
| Bedrock global profile, Agent Platform (Vertex AI) global | `above_200k/global.anthropic.…`, `above_200k/claude-sonnet-4-5@20250929` | 6.00, 22.50 |
| Bedrock `eu.`, `us.` and other geographic profiles, Agent Platform regional and multi-region | `above_200k/eu.anthropic.…`, `above_200k/regional/claude-sonnet-4-5@20250929` | 6.60, 24.75 |

Foundry bills Claude at the Claude API's rates, and Sonnet 4.5 runs there on global deployments only. Claude 4.6 and later models, except Haiku 5.5, have their 1M window at the standard price, and Haiku 4.5 has no long prompt price. A cost a client reports, such as Claude Code's own estimate, is never the cost; the [rows that count](#which) are.

## Not priced yet {#unknown}

| | |
| --- | --- |
| A message with no counts | A count error: no cost, listed on its own, never zero. |
| No row for the model under the message's provider on its day | Not priced yet: listed with its token counts and no cost, never zero. |
| No provider, and the providers in the table charge differently for the model, or none has a row | Not priced yet. Sending the provider, or putting the message under a contract, prices it. |
| A kind with tokens and no row | Listed on the message and left out of the sum. The rest of the message is priced. |
| A service tier with no row for the model | Not priced yet, named with the tier, such as `openai/gpt-6.2-sol (service tier flex)`, so you see which tier's rows are missing while the model's standard rows are there. |

Every report shows messages not priced yet on a line of their own with their token counts. In the [check](/account/bills#reconciliation), their cost is part of what no message explains until a row is added.

## File format {#file}

```csv
provider,model,kind,price_per_million,valid_from
anthropic,claude-opus-5,input,15.00,2026-01-01
anthropic,claude-opus-5,output,75.00,2026-01-01
anthropic,claude-opus-5,cache_read,1.50,2026-01-01
anthropic,claude-opus-5,cache_write,18.75,2026-01-01
```
