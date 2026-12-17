---
title: "Token entry schema"
description: "The fields of a token entry, the API noun for one message or one session record, as the token entries endpoint and CSV import take them."
---

A token entry is one message, or one session with its messages, as the [token entries endpoint](/collect/token-entries) takes them, one entry or a list. [CSV import](/collect/manual#csv) takes the same fields as columns.

## Fields {#fields}

| Field | Meaning |
| --- | --- |
| `agent_harness` | The product the agent ran on, such as `claude-code` or `support-desk`. Required. |
| `agent_name` | A label for the agent, such as "review bot". Optional. |
| `provider` | Who charges for the model calls, spelled as bills spell it: `anthropic`, `openai`, `aws_bedrock`, `azure_foundry` or any other name in small letters, digits and `_`. Optional; send it when you know it. It is never guessed from the model's name, and the contract's provider wins. With the model and the contract it picks the [price table](/reference/pricing-tables) rows. |
| `model` | The model that did the work, such as `claude-sonnet-4-5`. Required. See [Model names](#model). |
| `started_at`, `ended_at` | When the session started and ended. Required. |
| `tokens` | Required unless `usage` is sent. Counts by kind: `input`, `output`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `cache_write_30m`, `cache_write_12h` and `web_search`, or another kind your [price table](/account/price-table) has a row for. A kind left out has no tokens; no kind at all is a count error. Any other kind, such as a typo like `outptu`, gets `400` naming it and the kinds above. A known kind with no price for the model is listed in `unpriced_kinds` and leaves the rest priced. See [token kinds](/reference/data-model#token-kinds). |
| `usage` | Instead of `tokens`: the `usage` object of one Anthropic or OpenAI API response, as it came. Read on the server; see [Usage objects](#usage). |
| `usage_format` | Whose usage object `usage` is: `anthropic` (Messages API), `openai` (Responses or Chat Completions API, and OpenRouter) or `litellm`. Required with `usage`. It names the shape, not who charges: send `provider` for that. |
| `response_id` | The provider's `id` for the API response, such as `msg_…` or `resp_…`. Optional. It becomes the message id, and the session id when there is no `session_id`, so sending the same response again counts it once. Not with `messages`. |
| `reported_cost` | The agent's own cost figure in US dollars, as a number or a decimal string such as `"0.031"`. Optional. Kept as a signal; the cost shown is counts × the [price table](/account/price-table). |
| `summary` | What the session did, from one line to a short report. With the tag values, the only text stored while content text is off (see [Security and privacy](/security)). |
| `facts` | Session facts: `turns`, `tool_calls`, `retries`, `duration_seconds`, `subagents`, `files_touched`, `result` (a URL such as the pull request). All optional. Any other fact is kept as a signal. |
| `feature`, `project` | Where it belongs: a feature key such as `KD-214`, a project by key. Optional. A tag named here wins over every rule; without one, [rules split it](/attribute/rules#order). |
| `tags` | Any other tags, such as `{"purpose": "code-review"}`. One value per tag name. Optional. Tags sent here win over rules. |
| `signals` | Names and values that may help to assign the session, which [rules](/attribute/rules) read. Optional and open. See [Signals](#signals). |
| `session_id` | The agent harness's id for the session. Required for a session record. A message seen again with the same session id and message id is the same record. |
| `messages` | The session's model calls. Optional for a session record; with them, a session that telemetry also reported is counted exactly once, call by call. See [Messages](#messages). |
| `splits` | How the session is split. Optional; without it the session is one split, or rules split it. See [Splits](#splits). |
| `local_id` | The sender's own id for the entry, such as `claude-code:<session id>`. Optional. Sending it again adds nothing. |

Set by Token Controller: person, contract, cost, label, the defaults of the tags, the person's attributes. See [Which contract a message gets](/reference/data-model#contract).

## Signals {#signals}

These names have a field of their own. Any other name is kept as it came, such as `organization.id`, the organization an agent was signed in to, which the [shipped sign-in rule](/attribute/rules#defaults) reads, or `cloud.region`, the region the calls ran in, such as `europe-west1` or `eu`, which prices them at the [region's price](/reference/pricing-tables#regions).

| Signal | Meaning |
| --- | --- |
| `branch` | The git branch. |
| `working_directory` | The working directory. |
| `repository` | The repository as owner/name, such as `kestrel/storefront`. A URL or `github.com/kestrel/storefront` is read as the same `kestrel/storefront`, the form telemetry and `tc` use too. |
| `pull_request`, `pull_request_title` | The pull request number and title. |
| `subagent_type` | The subagent type. |
| `keys` | Keys found in prompts, the session title and the pull request title. Only the keys, never the text. |
| `config` | Values from the repository's `.tokencontroller.toml`, as `name: value`. |

A signal named like a tag, such as `project` or `contract`, is your own assignment: it runs before the organization's rules, wins over them, and counts under that tag value at once, even a new one. An entry carries at most 200 signals besides the named ones, each up to 10,000 characters. Names that hold content text, such as prompts or tool output, are removed on arrival unless your organization switches keeping content text on; see [Security and privacy](/security).

## Model names {#model}

The model is taken as it is sent. When the entry names a provider, a prefix of that provider's name is dropped, so `anthropic/claude-sonnet-4-5` with `"provider": "anthropic"` is priced as `claude-sonnet-4-5`. Without a provider, the provider is never read from the prefix: `anthropic/claude-sonnet-4-5` stays a model name of its own, and its messages are not priced yet. They are priced once a provider is sent, or once a [rule](/attribute/rules) or a hand assignment in the [review list](/attribute/review) puts them under a contract, whose provider then counts.

## Messages {#messages}

Each message is one model call. A session record's `tokens` are the sum of its messages'.

| Field | Meaning |
| --- | --- |
| `message_id` | The agent harness's id for the call, unique within the session. Required. For Claude Code it is the API request id (`req_…`), the id its telemetry sends for the same call. |
| `at` | When the call was made. Required. |
| `tokens` | Counts by kind, as above. Required. |
| `model` | The model of this call, when it differs from the session's. Optional. |
| `reported_cost` | The agent's own cost figure for this call, in US dollars. Optional; kept as a signal, never the figure. |

## Splits {#splits}

Each split has its own `tags` and a `fraction`; the fractions add up to 1. A split on a list of `message_ids` instead of a fraction covers exactly those messages.

## Usage objects {#usage}

A `usage` object is read into token kinds as each provider documents its fields. Anthropic's `service_tier: "batch"` and `speed: "fast"` become the signal `service_tier`, and `inference_geo` other than `global` the signal `cloud.region`, unless the entry sends that signal itself; they choose the [prices](/reference/pricing-tables#tiers). Any other field, such as `total_tokens`, or one a provider adds later, is kept in the received record and does not count; it never gets the entry refused. A count that is missing or `null` is 0, except the two every response carries: input and output.

| `usage_format` | Field | Token kind |
| --- | --- | --- |
| `anthropic` | `input_tokens` | `input`. Anthropic counts only the tokens that were neither read from nor written to the cache here. |
| `anthropic` | `output_tokens` | `output`, thinking tokens included. |
| `anthropic` | `output_tokens_details.thinking_tokens` | Not counted again: they are inside output. |
| `anthropic` | `cache_read_input_tokens` | `cache_read` |
| `anthropic` | `cache_creation.ephemeral_5m_input_tokens`, `cache_creation.ephemeral_1h_input_tokens` | `cache_write_5m`, `cache_write_1h`. They must add up to `cache_creation_input_tokens`. |
| `anthropic` | `cache_creation_input_tokens`, without `cache_creation` | `cache_write` |
| `anthropic` | `server_tool_use.web_search_requests` | `web_search`, one per search. `web_fetch_requests` is left out: a fetch costs only the tokens it brings in. |
| `anthropic` | `iterations` | The top-level counts hold the steps of type `message`, which are not counted again. Every other step is billed on top and read like the top level: a `compaction` step adds to the call's counts, and a step that names its own `model`, such as an `advisor_message`, is a message of that model, with the id `<response_id>:advisor_message:1`. |
| `openai` | `input_tokens` (Responses) or `prompt_tokens` (Chat Completions) | `input`, less the cached tokens and cache writes, which OpenAI counts inside it. |
| `openai` | `input_tokens_details.cached_tokens` or `prompt_tokens_details.cached_tokens` | `cache_read` |
| `openai` | `…_details.cache_write_tokens` | `cache_write_30m` and `cache_write_12h` from `cache_write_tokens_details`, else `cache_write`. |
| `openai` | `output_tokens` (Responses) or `completion_tokens` (Chat Completions) | `output`, reasoning tokens included. |
| `openai` | `output_tokens_details.reasoning_tokens` or `completion_tokens_details.reasoning_tokens` | Not counted again: they are inside output. Never send them as a `reasoning` kind next to output. |
| `openai` | `cost` (OpenRouter) | `reported_cost`, unless the entry sends one. Kept as a fact, never the figure. |
| `openai`, `anthropic` | `deferred_tools_details.prompt_tokens`, `.completion_tokens` (OpenRouter, the same names in every shape) | The whole multi-turn run is counted. The native fields hold the last turn only: its cache reads and writes are kept, the prompt tokens of the turns before it count as `input`, and `output` is the run's completion tokens. |
| `anthropic` | `cost` (OpenRouter) | `reported_cost`, unless the entry sends one. Kept as a fact, never the figure. |
| `litellm` | `prompt_tokens` | `input`, less the cache reads and writes, which LiteLLM counts inside it. |
| `litellm` | `prompt_tokens_details.cached_tokens`, else `cache_read_input_tokens` | `cache_read` |
| `litellm` | `cache_creation_input_tokens` | `cache_write_5m`, `cache_write_30m`, `cache_write_1h` and `cache_write_12h` from `prompt_tokens_details.cache_creation_token_details`, else `cache_write`. |
| `litellm` | `completion_tokens` | `output`, reasoning included. |
| `litellm` | `server_tool_use`, `service_tier`, `inference_geo`, `speed`, `iterations` | As for `anthropic`, except that LiteLLM's counts already hold a compaction step: only a step that names its own `model` is a message of its own. |

An object sent as `openai` that has `prompt_tokens` and Anthropic's `cache_creation_input_tokens` or `cache_read_input_tokens` is LiteLLM's and is read as `litellm`.

A field that belongs to the other shape, such as `prompt_tokens` with `"usage_format": "anthropic"`, gets `400` naming it. So does `usage` together with `tokens` or `messages`: a usage object is one API response, so send each response as its own token entry with its `response_id`, under the same `session_id` when they belong together.
