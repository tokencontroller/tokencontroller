---
title: "Telemetry push"
description: "Settings for Claude Code, Codex CLI, Gemini CLI, Copilot CLI and Cursor Enterprise to push every model call over OpenTelemetry, and what telemetry can and cannot see."
---

If you want every agent's usage counted without asking each person to install something, you may let the agents report it themselves. Claude Code, Codex CLI, Gemini CLI, Copilot CLI and Cursor Enterprise can push their usage straight to your organization over OpenTelemetry. Nothing is installed on anyone's machine. Every agent sends to the same ingest URL, `https://app.tokencontroller.com/api/v1/ingest/otlp`, with your organization token (`tc_org_…`, under _Settings_ in the web app).

## Settings by agent {#settings}

| Agent | Where to set it | Ingest URL | Token | Also set |
| --- | --- | --- | --- | --- |
| [Claude Code](#claude-code) | Managed settings, `env` | `OTEL_EXPORTER_OTLP_ENDPOINT` | `OTEL_EXPORTER_OTLP_HEADERS` | `CLAUDE_CODE_ENABLE_TELEMETRY`, `OTEL_LOGS_EXPORTER`, `OTEL_METRICS_INCLUDE_REPOSITORY` |
| [Codex CLI](#codex) | `[otel]` in `config.toml` | `exporter.otlp-http.endpoint`, ending in `/v1/logs` | `headers` | `protocol = "binary"`, `log_user_prompt = false` |
| [Gemini CLI](#gemini-cli) | `GEMINI_TELEMETRY_*` variables, or `telemetry` in `settings.json` | `GEMINI_TELEMETRY_OTLP_ENDPOINT` | `GEMINI_TELEMETRY_OTLP_HEADERS` | `GEMINI_TELEMETRY_ENABLED`, `GEMINI_TELEMETRY_OTLP_PROTOCOL=http` |
| [Copilot CLI](#copilot-cli) | Environment variables | `OTEL_EXPORTER_OTLP_ENDPOINT` | `OTEL_EXPORTER_OTLP_HEADERS` | Nothing; leave message content capture off. |
| [Cursor Enterprise](#cursor) | _Team Settings_ > _OpenTelemetry Export_ in Cursor | Base URL | Auth header | Logs on; conversation content off. |

The ingest endpoint takes OTLP over HTTP, as protobuf or JSON, plain or gzip. It does not take gRPC.

The endpoint stores what it received as a received record, after removing content text (prompts, responses, tool output, file contents), unless your organization switches keeping it on. Nothing is refused for content text; the answer says how many records lost some. Turning prompt logging off in the agent still sends less data. See [What the usage endpoints keep](/collect#received).

Each model call becomes a message with its token counts by kind, such as input, output, cache read and cache write; kinds are open names (see [token kinds](/reference/data-model#token-kinds)). Every other record, such as a tool run or a commit counter, is kept as an activity with its kind name. Cost comes from the [price table](/account/price-table) for every agent; the cost figure Claude Code sends along is kept as a signal and never shown as the cost.

The person of a message is the member whose email the agent reports, else the person who created the organization token. Claude Code reports the email it is signed in with, so that address must be the member's. Codex signed in with an API key, Gemini CLI with an API key, and Copilot CLI report no email: their messages all land on the token's creator, so split them by repository or by agent with [rules](/attribute/rules) rather than by person. Every other attribute the agent sends stays on the message as a [signal](/reference/data-model#signals).

| Agent | Provider it reports | Sign-in it reports |
| --- | --- | --- |
| Claude Code | Its route, `anthropic.provider`: the Anthropic API, Bedrock, Vertex or Foundry | `organization.id` for a claude.ai or Console sign-in |
| Gemini CLI | Its sign-in, `auth_type`: a Gemini API key or Google sign-in, or Vertex AI | |
| Copilot CLI | `gen_ai.provider.name`, when it names a provider the price table knows | |
| Codex CLI, Cursor | None | |

A message without a provider is priced when every provider in the price table charges the same for its model; otherwise it is [not priced yet](/account/price-table#missing) until it gets a contract. A shipped sign-in rule puts Claude Code messages with an `organization.id` under that organization's own contract; see [which contract a message gets](/reference/data-model#contract).

## Claude Code {#claude-code}

An administrator adds this to Claude Code's managed settings. On a Claude Team or Enterprise plan, an owner can paste it under claude.ai _Organization settings_ > _Claude Code_ > _Managed settings_, with no file on anyone's machine. One person can try it first in their own `~/.claude/settings.json`.

```json
{
  "env": {
    "CLAUDE_CODE_ENABLE_TELEMETRY": "1",
    "OTEL_METRICS_EXPORTER": "otlp",
    "OTEL_LOGS_EXPORTER": "otlp",
    "OTEL_EXPORTER_OTLP_PROTOCOL": "http/protobuf",
    "OTEL_EXPORTER_OTLP_ENDPOINT": "https://app.tokencontroller.com/api/v1/ingest/otlp",
    "OTEL_EXPORTER_OTLP_HEADERS": "Authorization=Bearer tc_org_…",
    "OTEL_METRICS_INCLUDE_REPOSITORY": "true"
  }
}
```

The exporter adds `/v1/metrics` and `/v1/logs` to the endpoint itself. Each model call is one message, from its log event. Of the metrics, counters such as commits and pull requests are kept as activities; the token and cost counters are left out, because the log events already count every call. `OTEL_METRICS_INCLUDE_REPOSITORY` adds the repository, a signal a rule can turn into the project.

### Web searches {#web-search}

Claude Code's web search tool runs each search in a side call to a small model, and the provider charges every search on top of that call's tokens: 0.01 US dollars on Anthropic. Both parts land on the session:

| | Telemetry | Session files (`tc`) |
| --- | --- | --- |
| The side call | A message of its own, priced by its tokens, with the signal `query_source` `web_search_tool`. | Not in the file, so not counted. |
| The searches | A message named `web_search:` and the tool use id, with one `web_search` for each search tool call that succeeded. Claude Code does not report how many searches a call ran. | The same message, with the number of searches Claude Code wrote in the tool result. |

Sent both ways, the session file's count replaces telemetry's, and nothing counts twice. A model call that runs searches itself, through the API's web search tool, carries its own `web_search` count.

## Codex CLI {#codex}

In `config.toml` (in `CODEX_HOME`, by default `~/.codex`):

```toml
[otel]
log_user_prompt = false
exporter = { otlp-http = {
  endpoint = "https://app.tokencontroller.com/api/v1/ingest/otlp/v1/logs",
  protocol = "binary",
  headers = { "Authorization" = "Bearer tc_org_…" }
}}
```

Codex sends the URL as written, so it ends in `/v1/logs`. Codex telemetry names no provider. The [CLI](/collect/cli) also reads Codex session files, which adds the provider Codex reports and the branch, and lets people check before they submit.

## Gemini CLI {#gemini-cli}

```sh
GEMINI_TELEMETRY_ENABLED=true
GEMINI_TELEMETRY_OTLP_ENDPOINT=https://app.tokencontroller.com/api/v1/ingest/otlp
GEMINI_TELEMETRY_OTLP_PROTOCOL=http
GEMINI_TELEMETRY_OTLP_HEADERS="Authorization=Bearer tc_org_…"
GEMINI_TELEMETRY_LOG_PROMPTS=false
```

The same settings go in `settings.json` under `telemetry`: `enabled`, `otlpEndpoint`, `otlpProtocol`, `otlpHeaders` and `logPrompts`. Gemini CLI sends gRPC unless told otherwise, so `http` is required. `logPrompts` set to `false` is optional and sends less data. Session files are not read.

## Copilot CLI {#copilot-cli}

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://app.tokencontroller.com/api/v1/ingest/otlp
OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer tc_org_…"
```

Setting the endpoint switches telemetry on. Copilot CLI reports each model call as a trace span, which Token Controller reads. Leave `OTEL_INSTRUMENTATION_GENAI_CAPTURE_CONTENT` (older versions: `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT`) off to send less data; the calls count either way. Session files are not read.

## Cursor Enterprise {#cursor}

Cursor pushes from its own servers, so an administrator sets it up once in Cursor under _Team Settings_ > _OpenTelemetry Export_:

- **Base URL**: `https://app.tokencontroller.com/api/v1/ingest/otlp`, with no `/v1` at the end; Cursor adds the paths.
- **Auth header**: `Authorization: Bearer tc_org_…`.
- Test the connection, then enable it. Keep logs on: each model call is a log event. Leave conversation content export off.

Cursor uses its own names for the same fields; Token Controller maps them. Session files are not read.

## Resource attributes are signals {#tags}

Agents that read `OTEL_RESOURCE_ATTRIBUTES`, such as Claude Code and Copilot CLI, can send a value with every message from everyone who gets the setting, for example with one managed settings file per team:

```sh
"OTEL_RESOURCE_ATTRIBUTES": "purpose=product"
```

A resource attribute arrives as a [signal](/attribute/rules#signals). When its name is one of your tag names, such as `purpose`, it is the sender's own assignment: it sets that tag on the message and wins over your rules. Any other name stays a signal that a rule can read. A person's team and department come from their [attributes](/account/attributes). Resource attributes are the same for every session on a machine, so they suit a purpose or an environment, not features.

### Regions {#regions}

On Vertex and Azure a model costs more in a region than on the global endpoint, and the agents do not report where they ran. Send it as `cloud.region`, the OpenTelemetry name for it, so messages get the [regional price](/account/price-table#regions):

```sh
"OTEL_RESOURCE_ATTRIBUTES": "cloud.region=europe-west1"
```

Use the region Claude Code runs in on Vertex (its `CLOUD_ML_REGION`), or `eu` or `us` for an Azure Data Zone deployment. Join it to other attributes with a comma, such as `cloud.region=eu,purpose=product`.

## What telemetry sees, and what it does not {#sees}

Each model call in telemetry is one message: token counts by kind, model, person, repository, the provider where the agent reports it, and the ids of the session and message. Telemetry does not see the branch, the pull request or a summary. Organizations that only push telemetry get cost on projects, by a rule on the repository, and nobody submits anything. Adding the [mod](/collect/claude-code) or the [CLI](/collect/cli) puts cost on features, with the person's own check.

When telemetry and a session file describe the same model call, by session id and message id, it counts once. For Claude Code that message id is the API request id (`req_…`): telemetry sends it with every call, and the CLI submits it from the session file. Where the ids do not match, such as Codex telemetry, which gives a call no id of its own, calls are matched one by one on time, model and token counts, inside one person's sessions that overlap in time. Both received records stay; one message counts.

On the hosted service, an organization takes in a limited number of [messages and received bytes per day](/plans#messages). Above it, the endpoint answers `429` and none of the batch's messages count.
