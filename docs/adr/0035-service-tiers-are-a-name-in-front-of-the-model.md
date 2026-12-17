# Service tiers are a name in front of the model

An API builder's nightly summarizer runs on Anthropic's Batch API, which costs half; a support bot may run on OpenAI's Flex processing (half) or Fast mode (twice), and a US-only Anthropic call costs 10 percent more. Token Controller priced all of them at the standard price, so a batch job showed twice its cost. OpenAI's 30-minute and 12-hour cache writes were read into their own token kinds but had no price rows.

- **A tier is a name in front of the model, like a region (ADR 0032).** The managed table keeps LiteLLM's tier prices with the tier in front: `batch/<model>`, `flex/<model>`, `fast/<model>` (OpenAI's Priority processing, renamed Fast mode) and `ultrafast/<model>`, and Anthropic's fast mode from LiteLLM's multiplier. Each tier also gets the regional names, so a US-only batch call is `batch/us/<model>`. Where Anthropic documents the Batch API as half of every price and LiteLLM lacks a kind, the half is worked out.
- **A message says its tier with the signal `service_tier`.** Anthropic's usage object sets it from `service_tier: "batch"` and `speed: "fast"`, and `cloud.region` from `inference_geo`; a token entry sends it as a signal for OpenAI, whose batch output does not say it. `standard`, `standard_only`, `default`, `auto`, `on_demand` and `scale` are the standard tier; `priority` reads as `fast`. Anthropic's Priority Tier is billed at standard prices, so its `priority` sets nothing.
- **A tier never falls back to the standard price.** For tier _t_ each kind takes the first row of `t/<region>/<model>`, `t/regional/<model>`, `t/<model>`; with none, the message is not priced yet. A web search fee is the same in every tier and region and is copied to each name.
- **OpenAI's cache writes by length get rows.** LiteLLM's 12-hour write price becomes `cache_write_12h`, and a model with one has its plain write price as `cache_write_30m` too.
- **Not priced is never zero, also in the answer.** `POST /token-entries` answers `cost: null` when none of the entry's messages is priced, with `not_priced_yet` and `unpriced_kinds`, instead of `"0.00"`.

## Why

A tier changes the price of every kind of one model, which is what a row's model name already selects; a field on the price row would change the row, the file, the table screen and the API for the same result. Falling back to the standard price would hide a wrong figure, which the price table rule forbids (ADR 0024): a missing tier row shows as not priced yet and can be added by hand.

## Consequences

- About 3,900 more managed rows, found through the same index by model name.
- Messages taken in before this change keep their figures unless they carry `service_tier` or `cloud.region`. A batch call sent before keeps its standard price; sending it again with its `response_id` does not change it, as the message is already on record.
- Telemetry carries no service tier today; Claude Code's fast mode sent as telemetry is still priced as standard.
