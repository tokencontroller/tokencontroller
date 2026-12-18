---
title: "Price table"
description: "The price table is the only cost basis: the built-in table from LiteLLM's price list with our own rows on top, regional prices, names a cloud gives a model, your own rows for every contract or for one, rates imported from Claude Code's managed settings, your own file when self-hosted, and what happens when a message cannot be priced yet."
---

Your providers may charge different prices for the same model, and you may have negotiated prices of your own. The price table is the only thing that turns token counts into cost, so every report shows cost at the same prices. A message the table cannot price for certain is shown as not priced yet, with its token counts, never as zero.

## Rows {#rows}

| Column | Example |
| --- | --- |
| Provider | `anthropic` |
| Model | `claude-opus-5` |
| Token kind | `input`, `output`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `cache_write_30m`, `cache_write_12h`, `web_search`, or any other kind a source sends |
| Price per million tokens | `15.00`, in US dollars |
| Valid from | `2026-09-01` |
| Contract | Optional. A row for one contract wins over the rows for every contract from the same source. A row you entered by hand for every contract still wins over an [imported](#claude-code) row of one contract. |
| Attribute | Optional, such as `team: platform`. The row counts only for messages of people who hold that value on the message's day. Rows [from Claude Code's managed settings](#claude-code) use it. |

A message's cost uses the rows valid on the message's day, kind by kind. A row is a record: a new price is a new row with a later valid-from date, and figures as of an earlier date keep the earlier price. Only kinds with a row are summed; a kind with no row is listed on the message and the rest of it is still priced. `cache_write` is a cache write of unknown duration and is priced as 5 minutes. See [token kinds](/reference/data-model#token-kinds) and the [reference](/reference/pricing-tables).

## Where the table comes from {#source}

Every edition, hosted or self-hosted, comes with the same built-in table, the managed table: the prices of [LiteLLM's price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json), which its maintainers keep for thousands of models across the providers, with a few rows of our own on top for models the list lacks or prices it has wrong. We refresh it from LiteLLM every week, and it comes with each new image. Your organization adds rows and overrides rows; your row wins. A self-hosted instance can also bring a file of its own; see [Configuration](/self-hosting/configuration#price-table). Which providers and token kinds are taken from LiteLLM is under [Price tables](/reference/pricing-tables#source).

## Your own rows {#overrides}

Under _Price table_, an org manager chooses _Add a row_ for a model the built-in table lacks, or for a price you negotiated: the same provider, model and token kind with a valid-from date. Your row wins over the managed row from that date. Leave _Contract_ empty for every contract, or pick one when only that contract has the price, such as a discount on one API account. A wrong row is reversed, never edited.

## Regions {#regions}

On Google Cloud's Agent Platform (formerly Vertex AI) and Azure, where a model runs changes its price: an Agent Platform regional or multi-region endpoint, such as `europe-west1` or `eu`, costs 10 percent more than the global one, and so does an Azure Data Zone deployment. The built-in table has those prices, with the region in front of the model, such as `regional/claude-sonnet-4-5@20250929` or `eu/gpt-5.1`. A message is priced at them when it says where it ran, in the signal `cloud.region`; without it, it gets the global price and your check shows the difference as what no message explains.

| Where your calls run | Send |
| --- | --- |
| Agent Platform, a regional or multi-region endpoint | `cloud.region` = the region Claude Code uses, such as `europe-west1` or `eu` (the value of `CLOUD_ML_REGION`) |
| Agent Platform, the global endpoint | Nothing, or `cloud.region=global` |
| Azure OpenAI, a Data Zone deployment | `cloud.region=eu` or `cloud.region=us`. Claude on Foundry has one price wherever it runs, so it needs nothing. |
| Azure, a Global deployment | Nothing |
| Bedrock | Nothing: a cross-region profile such as `eu.anthropic.…` has its own price. An in-region model can send its AWS region, such as `eu-central-1`. |

With telemetry, add it to `OTEL_RESOURCE_ATTRIBUTES` in the same managed settings; see [Telemetry](/collect/telemetry#regions). With the token entries endpoint, send it as a signal. A region the table has no row for gets the global price. Anthropic's US-only inference (`inference_geo: "us"`, 10 percent more) is read from its usage object.

The Batch API, OpenAI's Flex processing and fast mode have prices of their own too, with the tier in front of the model, such as `batch/claude-sonnet-5`. A message says its tier with the signal `service_tier`; see [Service tiers](/reference/pricing-tables#tiers).

Some models cost more when one call's prompt is long, such as Claude Haiku 5.5 over 100,000 tokens. Those prices have the threshold in front, such as `above_100k/claude-haiku-5-5`, and each message whose input, cache reads and cache writes add up to more is priced at them; see [Long prompts](/reference/pricing-tables#long-prompts).

## Names a cloud gives a model {#names}

Bedrock can report an application inference profile or a provisioned model by its ARN, and Codex on Azure and Claude Code on Foundry report the deployment name: Claude Code calls Foundry with the deployment names set in `ANTHROPIC_DEFAULT_OPUS_MODEL`, `ANTHROPIC_DEFAULT_SONNET_MODEL` and `ANTHROPIC_DEFAULT_HAIKU_MODEL` ([Anthropic: Microsoft Foundry](https://code.claude.com/docs/en/microsoft-foundry)). A deployment named after its model ID, such as `claude-sonnet-4-5`, is priced as that model; any other name, such as `sonnet-team` or `gpt51-dz`, is not a model name the table knows, so those messages are not priced yet. Under _Price table_, choose _Price as a model_ beside such a message, or _Price a name as a model_, and give the model it serves, under the same provider, such as `eu.anthropic.claude-sonnet-4-5-20250929-v1:0` for an EU profile, `claude-sonnet-4-5` for a Foundry Claude deployment or `gpt-5.1` for an Azure GPT deployment. That adds your own rows for the name, with every price the model has had, its long prompt, regional and tier prices too (such as `above_100k/<the name>` and `eu/<the name>`), and the messages are priced at once. An Azure OpenAI Data Zone deployment whose messages carry `cloud.region` `eu`, such as `gpt51-dz` priced as `gpt-5.1`, then costs the model's EU Data Zone price, as the model itself does. Foundry bills Claude at the Claude API's rates wherever the deployment runs, so the table has one price for Claude on Foundry and `cloud.region` does not change it. A name priced under a provider does not give its messages that provider: when the agent names none, as Codex does, give them their contract with a [rule on `model`](/collect/telemetry#codex). The rows are yours: a later price change of the model does not move them, so price the name again after one. Reverse them like any row of your own.

## From Claude Code's managed settings {#claude-code}

On a Claude Enterprise plan, your admins can set `modelPricing` in Claude Code's [server-managed settings](https://code.claude.com/docs/en/settings-reference#modelpricing), so developers see cost at the rates your organization pays: a multiplier, and rates per model for input, output, cache reads and cache writes. Set it once for everyone or once per group. Token Controller imports those rates as rows of your Claude contract, so a session costs the same in reports as it did on the developer's screen.

1. Your organization's primary owner creates an Admin API key in claude.ai under _Organization settings_, _API_, with the scope `read:claude_code_managed_settings`.
2. Under _Price table_, an org manager chooses _Connect Claude Code prices_, pastes the key, picks the contract your Claude Code sessions run under, and picks the attribute that says who is in which group, such as `team`.
3. The connection lists every group with its rates. Pick the attribute value for each group, such as `team: platform`, and make sure its people hold that value under [Attributes](/account/attributes).

Anthropic does not tell other apps who is in which group, so the attribute is how Token Controller knows. A person holds one value per attribute name, so they meet one group, the same as in Claude Code. A group without a value is listed and not imported. The rates of _Everyone else_ apply to every other message under the contract.

Anthropic's API shares group-based configurations only. While your organization gives everyone one organization-wide configuration, the connection imports nothing and says so. To import, switch to group-based configurations; a catch-all with your rates and no groups is enough.

| In Claude Code | In the price table |
| --- | --- |
| `overrides` for a model | Rows for `input`, `output`, `cache_read` and every cache write kind of that model and its dated versions, such as `claude-sonnet-4-6-20260115`, times the multiplier |
| `multiplier` | Every other Claude model of the contract's provider at the built-in price times the multiplier |
| A group's settings | The same rows with the group's attribute value |
| A rate that changes | A new row valid from the day the settings changed |
| A rate removed | The built-in price again, from the day it went |
| A group's settings without a rate for a model | The built-in price for the group's people, even where _Everyone else_ has a rate, as in Claude Code |
| A group deleted or left without a value | Its people get the rates of _Everyone else_ again, from the day of the import that noticed |
| _Everyone else_ cleared, or a switch to one organization-wide configuration | The built-in price again, from the day of the import that noticed |

Imported rows show as _imported_ and are read again once a day; _Import now_ reads them at once. They are never edited by hand. **Your own rows win.** Where you entered a row by hand for the same model and kind, for this contract or for every contract, the import leaves that price alone and lists it under _Clashes_. Reverse your row to let the imported rate count.

The key is stored sealed and only its last four characters are shown. Only `modelPricing` is kept from the settings; nothing else your admins set leaves Anthropic.

## When a message cannot be priced yet {#missing}

| | Shown as |
| --- | --- |
| A message without token counts | A count error. It has no cost and is listed on its own. |
| A model with no row on the message's day | Not priced yet. A name a cloud gives a model, such as an inference profile ARN, is priced once you [price it as a model](#names). |
| A message with no provider, and the providers in the table charge different prices for its model | Not priced yet. With no provider, a message is priced only when every provider in the table charges the same for that model. |

The provider is never guessed from the model's name. A model name such as `anthropic/claude-sonnet-4-5` that arrives without a provider stays not priced yet until a provider is sent or the message gets a contract, whose provider then counts.

A message not priced yet keeps its token counts and shows on its own line in every report. The _Price table_ screen lists every message without a cost, and the [check](/account/bills#reconciliation) of a bill lists them too: their cost is part of what no message explains until the counts or the row arrive.
