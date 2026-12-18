---
title: "Token entries endpoint"
description: "Report messages from any agent with one HTTP call per session. A token entry is one message or one session record."
---

You may run an agent of your own, such as a support bot, that no collector of ours knows. Any agent that can make an HTTP call can report its own usage. A token entry is one message, or one session with its messages. Send one per session.

## The call {#call}

Create a service token under Settings > API tokens, then send one call per model call or per session. This runs as written on a new organization:

```bash
curl https://app.tokencontroller.com/api/v1/token-entries \
  -H "Authorization: Bearer $TC_SERVICE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "agent_harness": "support-desk",
    "agent_name": "email answers",
    "provider": "anthropic",
    "model": "claude-sonnet-5",
    "session_id": "support-desk:1182",
    "started_at": "2026-03-18T09:12:00Z",
    "ended_at": "2026-03-18T09:14:10Z",
    "tokens": { "input": 4120, "output": 610, "cache_read": 18200 },
    "summary": "Answered refund question for order 1182",
    "project": "support",
    "tags": { "client": "acme" },
    "signals": { "queue": "refunds" }
  }'
```

:::caution[A session's totals are priced as one call]
A token entry without `messages` stands for one model call with its totals. Some prices depend on the size of one call's prompt: Claude Haiku 5.5 costs five times as much per token over 100,000 prompt tokens, and several OpenAI and Gemini models cost more over 200,000 or 272,000 (see [Long prompts](/reference/pricing-tables#long-prompts)). Ten calls of 15,000 tokens sent as one 150,000-token entry are priced at the long rate. For those models, send one entry per call, or one session entry with each call in `messages`.
:::

The `Content-Type: application/json` header is required; without it the answer is `415`. The person who created the service token is the person of the message. `tokens` holds the counts by kind; a kind left out has no tokens, and any other kind, such as `cache_write_1h`, is sent by its name. A token entry with no kind at all is a count error with no cost. When your agent calls a provider's API directly, send its `usage` object instead of `tokens`: see [Paste the provider's usage object](#usage).

Send `provider` when you know who charges for the calls, spelled as bills spell it, such as `anthropic`, `aws_bedrock` or `openai`. It is never guessed from the model's name. Without it, the message is priced when every provider in the price table charges the same for its model, and is otherwise [not priced yet](/account/price-table#missing) until it gets a contract.

`project` and `client` are built-in tag names, so `support` and `acme` count at once and come back in `unknown_tags` until someone records them. A tag name of your own, such as `purpose`, must be added by an org manager first (see [Tags](/account/tags#built-in)); a name the organization does not have gets `400`. `signals` takes anything else that may help to place the cost, by any name. A signal named like one of your tag names, such as `project`, is your own assignment and wins over rules. `reported_cost` is optional and is kept as a signal, never shown as the cost: the cost comes from the [price table](/account/price-table). Every field is in the [token entry schema](/reference/token-entry); the endpoint itself is on the [API page](/reference/api/messages#token-entries).

To send several token entries in one call, send a list of up to 1,000. Either all of them are saved or none. On the hosted service, a list that would pass the organization's [messages per day](/plans#messages) is refused with `429`.

## Paste the provider's usage object {#usage}

Each Anthropic and OpenAI API response carries a `usage` object and an `id`. Send them as they came, as `usage` and `response_id`, and say whose they are in `usage_format`. Token Controller reads them into [token kinds](/reference/token-entry#usage) on the server, so you never translate field names or work out which counts overlap.

An Anthropic Messages call:

```bash
curl https://app.tokencontroller.com/api/v1/token-entries \
  -H "Authorization: Bearer $TC_SERVICE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "agent_harness": "support-desk",
    "provider": "anthropic",
    "model": "claude-sonnet-5",
    "started_at": "2026-03-18T09:12:00Z",
    "ended_at": "2026-03-18T09:12:09Z",
    "response_id": "msg_01XFDUDYJgAACzvnptvVoYEL",
    "usage_format": "anthropic",
    "usage": {
      "input_tokens": 2048,
      "cache_creation_input_tokens": 248,
      "cache_read_input_tokens": 18200,
      "cache_creation": { "ephemeral_5m_input_tokens": 148, "ephemeral_1h_input_tokens": 100 },
      "output_tokens": 503,
      "output_tokens_details": { "thinking_tokens": 120 },
      "server_tool_use": { "web_search_requests": 1, "web_fetch_requests": 0 },
      "service_tier": "standard",
      "inference_geo": "global"
    },
    "tags": { "client": "acme" }
  }'
```

An OpenAI Responses call; the `usage` of a Chat Completions call, with `prompt_tokens` and `completion_tokens`, goes in the same way:

```bash
curl https://app.tokencontroller.com/api/v1/token-entries \
  -H "Authorization: Bearer $TC_SERVICE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "agent_harness": "support-desk",
    "provider": "openai",
    "model": "gpt-5",
    "started_at": "2026-03-18T10:00:00Z",
    "ended_at": "2026-03-18T10:00:12Z",
    "response_id": "resp_67ccd2bed1ec8190b14f964abc0542670bb6a6b452d3795b",
    "usage_format": "openai",
    "usage": {
      "input_tokens": 1840,
      "input_tokens_details": { "cached_tokens": 1536 },
      "output_tokens": 420,
      "output_tokens_details": { "reasoning_tokens": 256 },
      "total_tokens": 2260
    },
    "tags": { "client": "acme" }
  }'
```

OpenAI counts cached tokens inside `input_tokens` and reasoning tokens inside `output_tokens`. Token Controller takes the cached ones out of input and leaves reasoning inside output, so this call is 304 input, 1,536 cache read and 420 output tokens, and nothing is counted twice. Copying the fields one by one into `tokens` would charge the cached tokens twice. The [token entry schema](/reference/token-entry#usage) lists how every field is read.

Thinking tokens are inside `output_tokens` too, and are not counted again. A field Token Controller does not read, such as one a provider added last week, is kept as it came and never gets the call refused.

`usage_format` says whose shape the object has, not who charges: an Anthropic model on Amazon Bedrock returns the Anthropic shape, so send `"usage_format": "anthropic"` with `"provider": "aws_bedrock"`. A field of the other shape that changes how the counts read, such as `prompt_tokens` or OpenAI's `cached_tokens` with `"usage_format": "anthropic"`, gets `400` naming it, and a provider's field put into `tokens`, such as `input_tokens`, gets `400` pointing to `usage`.

## Through LiteLLM or OpenRouter {#routers}

A call through a router comes back with the router's `usage` object. Send it as it came, the same way:

| Router | `usage_format` | What is read |
| --- | --- | --- |
| LiteLLM (SDK or proxy) | `"litellm"` (`"openai"` reads it too) | OpenAI's Chat Completions shape with Anthropic's `cache_creation_input_tokens` and `cache_read_input_tokens`. `prompt_tokens` holds the cache reads and writes, so both come out of input; `cache_creation_token_details` gives the writes by length. For a Claude model, `service_tier`, `inference_geo` and an advisor step in `iterations` are read as from Anthropic. |
| OpenRouter | `"openai"`, or `"anthropic"` for its Anthropic Messages API | Its Chat Completions, Responses or Messages `usage`. Its `cost` is kept as the message's `reported_cost`, a fact shown next to the figure, never the figure. For a multi-turn run, `deferred_tools_details` holds the whole run's `prompt_tokens` and `completion_tokens` in every shape, and the whole run is what is counted; the last turn's cache reads and writes keep their own prices, and the earlier turns' prompt tokens count as input. |

`provider` says who charges. With `"provider": "openrouter"` the message is [not priced yet](/reference/pricing-tables#unknown) until you add rows for OpenRouter's model names, such as `anthropic/claude-sonnet-5`, in your [price table](/account/price-table); its `reported_cost` is kept meanwhile. To price it at the model maker's list price instead, send that provider, such as `"provider": "anthropic"`, and the model's own name. Behind LiteLLM, send the provider LiteLLM calls, such as `anthropic` or `aws_bedrock`. With `"usage_format": "litellm"`, LiteLLM's model names with its route in front are read as the model behind the route: `bedrock/us.anthropic.claude-sonnet-5` (also `bedrock/converse/…` and `bedrock/invoke/…`) is `us.anthropic.claude-sonnet-5` on `aws_bedrock`, `vertex_ai/claude-sonnet-5` is `claude-sonnet-5` on `gcp_vertex`, and `azure/…`, `azure_ai/…`, `gemini/…`, `anthropic/…` and `openai/…` likewise. Without a `provider`, the route names it. With any other `usage_format`, a name with a `/` in it, such as OpenRouter's `anthropic/claude-sonnet-5`, stays a model of its own. Send the model name the cloud gives the model: on Bedrock that is `anthropic.claude-sonnet-5`, not `claude-sonnet-5`, which has no Bedrock row; for an alias of your own, [price the name as a model](/account/price-table#names).

## Service tiers and regions {#tiers}

The same tokens cost less on a provider's Batch API and more in fast mode or with US-only inference. Token Controller prices each message at the tier and region it says, with the signals `service_tier` and `cloud.region`:

| The call | What to send |
| --- | --- |
| Anthropic Batch API, fast mode, US-only inference | Nothing more: the usage object's `service_tier: "batch"`, `speed: "fast"` and `inference_geo: "us"` are read. |
| OpenAI Batch API | `"signals": { "service_tier": "batch" }`: the batch output does not say it. |
| OpenAI Flex, Fast or Ultrafast | `"signals": { "service_tier": "flex" }`, `"fast"` or `"ultrafast"`: copy the response's own `service_tier`. Its old name `priority` reads as `fast`. |
| OpenAI background completion window | `"signals": { "completion_window": "8h" }` or `"2h"`: copy the request's `background_options.completion_window`, as the response does not say it. The 2-hour window is priced 30 percent below Standard and the 8-hour window 40 percent below, on the models OpenAI offers them for (GPT-6.3 Astra, GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Terra, GPT-6 Luna). `"service_tier": "8h"` reads the same; `soonest` is the standard price. |
| OpenAI data residency | `"signals": { "cloud.region": "us" }` or `"eu"`. |

A standard tier (`standard`, `default`, `auto`) needs nothing. A tier the price table has no row for, such as Flex on a model without Flex processing, is not priced yet, never priced as standard; the list of models not priced yet names the tier, such as `openai/gpt-6.2-sol (service tier flex)`. See [Service tiers](/reference/pricing-tables#tiers).

## Sending again {#retries}

A call that timed out may have arrived. Send it again as it was: with a `response_id`, it is the same message, counted once, with or without a `session_id`. Without a `session_id`, the provider's response id is also the session id the answer names. Several calls of one session, each sent on its own with the same `session_id` and its own `response_id`, add up in that session. A token entry with neither a `session_id`, a `local_id` nor a `response_id` gets a new session each time it is sent, so a retry would count twice.

## What is kept {#received}

The endpoint stores the body it received as a received record before it reads it. A signal or session fact that holds content text, such as one named `prompt` or `response`, is removed first unless your organization switched keeping it on. The summary is kept. See [What the usage endpoints keep](/collect#received).

## The answer {#answer}

`201 Created` with what was saved, one object per token entry, or a list for a list:

```json
{
  "session_id": "support-desk:1182",
  "messages": 1,
  "cost": "0.01798",
  "currency": "USD",
  "label": "project_overhead",
  "unknown_tags": [],
  "not_priced_yet": 0,
  "unpriced_kinds": []
}
```

`cost` is the session's cost from the price table as of now, with every digit it has and at least two decimals, such as `"0.01798"` or `"3.00"`: it is not rounded to the cent, so the costs of many answers add up to what reports show. A message not priced yet, or a count error, adds nothing to it and shows on its own line in reports; `not_priced_yet` counts those messages, and `cost` is `null` when none of the session's messages is priced, never `"0.00"`. `unpriced_kinds` names token kinds the table has no price for, such as a new cache write; the rest of the message is priced. Token Controller accepts every token entry and fits the pieces together afterwards:

- A tag the entry names counts under that value at once, even a new one. A value not on record yet is listed in `unknown_tags` until someone with assign records it or reverses the tag.
- A token entry for a message Token Controller already has, by session id and message id, or by `response_id`, is the same record, counted once.
- A token entry dated before the [cutoff](/account/cutoff) is accepted, shown, and waits for an org manager to adjust it in.

Only a request that is not a token entry at all gets an error, as JSON with a code and a sentence that names the field, and no message is made from it:

| Status | When | Message, for example |
| --- | --- | --- |
| `415` | No `Content-Type: application/json` header. | `send the token entries as JSON with the header Content-Type: application/json` |
| `400` | Broken JSON. | `the body is not valid JSON: EOF while parsing a value at line 1 column 10` |
| `400` | A field is missing, has the wrong type or is not in the schema. In a list, the entry is named too. | `token entry 1 (counting from 0): tokens.output must be a whole number of tokens, 0 or more` |
| `400` | A provider's usage object in `tokens`, or `usage` without `usage_format`. | `usage_format is missing: say whose usage object usage is, "anthropic", "openai" or "litellm"` |
| `400` | A token kind Token Controller does not read and your price table has no row for, such as a typo. | `tokens.outptu is not a token kind Token Controller prices: use input, output, cache_read, …, or add a row for outptu to your price table first` |
| `400` | A tag name the organization does not have. | `purpose is not a tag or attribute name of the organization; an org manager adds names` |

## Tags {#placing}

Name a feature or a project in the call and add any tags, or let your rules set them from the signals you send. Tags named in the call win over every rule. When nothing places it, it is organization overhead with its person. See the [order](/attribute/rules#order).
