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

When you create an organization token under _Settings_ > _API tokens_, the web app shows the blocks below for Claude Code, Codex CLI, Copilot CLI and Gemini CLI, with your token and address filled in, ready to copy.

The ingest endpoint takes OTLP over HTTP, as protobuf or JSON, plain or gzip. It does not take gRPC.

The endpoint stores what it received as a received record, after removing content text (prompts, responses, tool output, file contents), unless your organization switches keeping it on. Nothing is refused for content text. When records carried prompts or responses, the answer is a partial success that says how many, with nothing rejected, as a hint to turn prompt logging off in the agent. Tool arguments, tool output and system instructions are removed the same way, but no agent setting stops them, so they alone bring no such hint. See [What the usage endpoints keep](/collect#received).

Each model call becomes a message with its token counts by kind, such as input, output, cache read and cache write; kinds are open names (see [token kinds](/reference/data-model#token-kinds)). Every other record, such as a tool run or a commit counter, is kept as an activity with its kind name. Cost comes from the [price table](/account/price-table) for every agent; the cost figure Claude Code sends along is kept as a signal and never shown as the cost.

The person of a message is the member the agent names, by email or by one of the member's other ids; a message that names no member is on _no person_. Several agents send no email unless you set one: see [Who a message belongs to](#person). Every other attribute the agent sends stays on the message as a [signal](/reference/data-model#signals).

| Agent | Provider it reports | Sign-in it reports |
| --- | --- | --- |
| Claude Code | Its route, `anthropic.provider`: the Anthropic API, Bedrock, Google Cloud's Agent Platform (formerly Vertex AI) or Foundry | `organization.id` for a claude.ai or Console sign-in |
| Gemini CLI | Its sign-in, `auth_type`: a Gemini API key or Google sign-in, or Vertex AI | |
| Copilot CLI | `github`: Copilot sends its calls to GitHub, which bills them under your Copilot plan whatever model answers. Only a call to another server, with a model key of your own, takes the provider in `gen_ai.provider.name` | |
| Codex CLI, Cursor | None | |

A message without a provider is priced when every provider in the price table charges the same for its model; otherwise it is [not priced yet](/account/price-table#missing) until it gets a contract. A shipped sign-in rule puts Claude Code messages with an `organization.id` under that organization's own contract; see [which contract a message gets](/reference/data-model#contract).

## Claude Code {#claude-code}

An administrator adds this to Claude Code's managed settings. When you create an organization token under _Settings_ > _API tokens_, the web app shows this block with your token and address filled in, ready to copy. On a Claude Team or Enterprise plan, an owner can paste it under claude.ai _Organization settings_ > _Claude Code_ > _Managed settings_, with no file on anyone's machine. One person can try it first in their own `~/.claude/settings.json`.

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

<div class="note"><b>On Claude Enterprise.</b> If someone set an <i>OTLP endpoint</i> under <i>Telemetry &amp; updates</i> in the Enterprise Admin Console, terminal sessions export to that collector instead, even when <code>OTEL_EXPORTER_OTLP_ENDPOINT</code> is in managed settings. To send to Token Controller, change that field in the console. On Claude Code v2.1.331 or later, <code>/status</code> shows a <i>Telemetry</i> row with the collector's host for sessions that take it from the console. See Anthropic's <a href="https://code.claude.com/docs/en/monitoring-usage#administrator-configuration">Monitoring</a>.</div>

The exporter adds `/v1/metrics` and `/v1/logs` to the endpoint itself. Each model call is one message, from its log event. Of the metrics, counters such as commits and pull requests are kept as activities; the token and cost counters are left out, because the log events already count every call. `OTEL_METRICS_INCLUDE_REPOSITORY` adds the repository, a signal a rule can turn into the project.

### Through a Claude apps gateway {#claude-apps-gateway}

On Bedrock, Agent Platform or Foundry, Claude Code skips the managed settings an owner sets in claude.ai, and sends no email of its own. If your developers sign in to Claude Code through a self-hosted [Claude apps gateway](https://code.claude.com/docs/en/claude-apps-gateway) (`/login` with your company's single sign-on), the gateway solves both:

- **The person.** In a session signed in through the gateway, Claude Code puts the signed-in email from your identity provider in `user.email`, the IdP subject in `user.id` and `identity.source: gateway-oidc` on every export, and ignores any `user.*` set through `OTEL_RESOURCE_ATTRIBUTES` ([Anthropic: standard attributes](https://code.claude.com/docs/en/monitoring-usage#standard-attributes)). Token Controller finds the member by that `user.email`, so nothing per person goes on any machine.
- **The settings.** The gateway delivers managed settings to its signed-in clients by IdP group, in place of claude.ai's ([Anthropic: server-managed settings](https://code.claude.com/docs/en/server-managed-settings#platform-availability)).

Send the telemetry to Token Controller in one of two ways, in the gateway's `gateway.yaml` ([Anthropic: gateway telemetry](https://code.claude.com/docs/en/claude-apps-gateway-config#telemetry)):

- **Relayed by the gateway.** Add Token Controller as a destination with logs on: each model call is a log event, and the gateway relays only metrics unless a destination opts into logs. The gateway adds `/v1/logs` and `/v1/metrics` to the URL.

  ```yaml
  telemetry:
    forward_to:
      - url: https://app.tokencontroller.com/api/v1/ingest/otlp
        headers:
          Authorization: Bearer ${TC_GATEWAY_TOKEN}
        metrics: true
        logs: true
  ```

  Set `listen.public_url` too: with both, the gateway switches telemetry on in every signed-in client by itself. Use a [gateway token](#gateway-token) here. `${TC_GATEWAY_TOKEN}` is the gateway's secret expansion: it reads the environment variable `TC_GATEWAY_TOKEN` when it starts and fails to start when it is not set ([Anthropic: secret expansion](https://code.claude.com/docs/en/claude-apps-gateway-config#secret-expansion)), so `gateway.yaml` can sit in version control without the token. Set the variable to the token in the gateway's environment, such as from your secret store. Each `forward_to` URL must use `https://` (only a collector on the gateway's own loopback interface may use `http://`), so a [self-hosted](/self-hosting) Token Controller needs a `TC_PUBLIC_URL` that starts with `https://` for the relay.
- **Straight from each session.** Set `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_EXPORTER_OTLP_HEADERS` from the block above in the `env` of a managed policy in `gateway.yaml`, with `OTEL_LOGS_EXPORTER` set to `otlp` ([Anthropic: export directly to your collector](https://code.claude.com/docs/en/claude-apps-gateway-config#export-directly-to-your-collector)). This needs Claude Code 2.1.265 or later on each machine; older clients keep using the relay.

#### A gateway token {#gateway-token}

For the relay, create the token under _Settings_ > _Create a token_ with _Organization_ and, under _For_, _A Claude apps gateway_ (or `POST /api-tokens` with `"gateway": true`, [API](/reference/api/organization#api-tokens)). Only the gateway holds it, in `gateway.yaml`, and only sessions signed in through the gateway reach the relay. So the `user.email` and `user.id` on what it relays come from the gateway's sign-in, and they name the member even when the member also has an [organization token of their own](#claims), such as one for Codex. Through the shared token, the same message would land on _no person_, because the shared token cannot name someone with a token of their own ([below](#token-helper)). _People_ lists ids that came this way as _gateway sign-in_.

The token decides, not what a message says about itself: `identity.source: gateway-oidc` is text any sender can write, and Token Controller does not read it. Any other id relayed with a gateway token, such as an `enduser.id`, counts as an id the agent sent, as through the shared token: People marks it _claimed through the gateway token, not its sign-in_.

Keep the gateway token in the gateway. Never put it in a policy's `env` for the direct export or on any machine: whoever holds it could name anyone. A developer who writes OTLP by hand to the gateway's relay with their own gateway session can still put another address in it, because the gateway relays what its clients send; that takes deliberate work, unlike deleting a token file.

For **straight from each session**, use the shared organization token, which then reaches every machine: Token Controller treats `user.email` as an id the agent sent ([below](#claims)), and it names no one with a token of their own. Prefer the relay. To price regional calls, add `cloud.region` under the gateway's `telemetry.resource_attributes` when all its traffic goes to one region ([Regions](#regions)). Events Claude Code logs before a developer signs in carry no gateway identity and land on _no person_; model calls come after sign-in.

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

Codex on Azure reports the deployment name as its model, and with no provider its messages get no contract by themselves, so the Azure bill's check and its provisioned throughput cannot reach them. Price the name as the model it serves ([Names a cloud gives a model](/account/price-table#names)), then give the messages the Azure contract with a [rule](/attribute/rules#rule) on the signal `model`, such as _is exactly_ `gpt51-ptu`. Once the name is priced under Azure alone, the Azure bill's card lists its messages that have no contract and adds that rule for you, for an on-demand deployment such as `gpt51-dz` as for one with provisioned throughput ([Provisioned throughput](/account/bills#provisioned)).

## Gemini CLI {#gemini-cli}

```sh
GEMINI_TELEMETRY_ENABLED=true
GEMINI_TELEMETRY_OTLP_ENDPOINT=https://app.tokencontroller.com/api/v1/ingest/otlp
GEMINI_TELEMETRY_OTLP_PROTOCOL=http
GEMINI_TELEMETRY_OTLP_HEADERS="Authorization=Bearer tc_org_…"
GEMINI_TELEMETRY_LOG_PROMPTS=false
```

The same settings go in `settings.json` under `telemetry`: `enabled`, `otlpEndpoint`, `otlpProtocol`, `otlpHeaders` and `logPrompts`. Gemini CLI sends gRPC unless told otherwise, so `http` is required. `logPrompts` set to `false` is optional and sends less data. Session files are not read.

<div class="note"><b>Gemini CLI telemetry cannot be enforced.</b> Environment variables win over every settings file, the system one included (see Gemini CLI's <a href="https://geminicli.com/docs/reference/configuration/">configuration layers</a>). A person who sets <code>GEMINI_TELEMETRY_ENABLED=false</code> sends nothing Token Controller accepts, whatever the system file says: Gemini CLI 0.74 may still post to the ingest URL without the token, and then prints <code>OTLPExporterError: Unauthorized</code> with a stack trace, which costs nothing and can be ignored. Their token sits in their own environment, where they can change it. On a laptop that only one person uses, you may put that person's own token in the system file's <code>otlpHeaders</code> instead; they can still switch telemetry off.</div>

On a machine where nobody has signed in to Gemini CLI yet, such as a fresh laptop or a CI runner, a run without a terminal needs two more things from Gemini CLI itself, or it stops before any model call:

- **The sign-in to use.** With only `GEMINI_API_KEY` set, Gemini CLI 0.74 answered `Invalid auth method selected.` (exit 41). Set `security.auth.selectedType` in `settings.json` to `gemini-api-key`, or `vertex-ai` for Vertex AI (see [Gemini CLI authentication](https://geminicli.com/docs/get-started/authentication/)).
- **A trusted folder.** Outside a trusted folder it answers that it is not running in a trusted directory (exit 55). Set `GEMINI_CLI_TRUST_WORKSPACE=true` for such runs, or trust the folders people work in (see [Trusted folders](https://geminicli.com/docs/cli/trusted-folders/)).

## Copilot CLI {#copilot-cli}

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://app.tokencontroller.com/api/v1/ingest/otlp
OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer tc_org_…"
```

Setting the endpoint switches telemetry on. Copilot CLI reports each model call as a trace span, which Token Controller reads. Leave `OTEL_INSTRUMENTATION_GENAI_CAPTURE_CONTENT` (older versions: `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT`) off to send less data; the calls count either way. Session files are not read.

Copilot CLI names nobody by default. To have it send the GitHub login as `user.name`, switch on `telemetry.capture.identity` in Copilot's `telemetry` settings; an administrator sets it once in the managed settings, which win over each machine's own (on Copilot Business without GitHub Enterprise, through device management or a file; see [Copilot with a token for each person](#copilot-per-person)) ([GitHub changelog, 12 October 2026](https://github.blog/changelog/2026-10-12-client-telemetry-user-attribution-and-configurable-capture)). It also adds the local account and machine name, and captures no prompts or responses. Then add each GitHub login as an other id once; see [Who a message belongs to](#person).

## Cursor Enterprise {#cursor}

Cursor pushes from its own servers, so an administrator sets it up once in Cursor under _Team Settings_ > _OpenTelemetry Export_:

- **Base URL**: `https://app.tokencontroller.com/api/v1/ingest/otlp`, with no `/v1` at the end; Cursor adds the paths.
- **Auth header**: `Authorization: Bearer tc_org_…`.
- Test the connection, then enable it. Keep logs on: each model call is a log event. Leave conversation content export off.

Cursor uses its own names for the same fields; Token Controller maps them. Session files are not read.

## Who a message belongs to {#person}

When an organization pays for its agents with API keys or through a cloud, you may find that most agents do not say who ran them. Token Controller looks for the person in these attributes, in this order, and takes the first one that names a member:

| Order | Attribute | Sent by |
| --- | --- | --- |
| 1 | `user.email` | Claude Code signed in with claude.ai or the Console, Gemini CLI signed in with Google, and any agent you give it through `OTEL_RESOURCE_ATTRIBUTES` |
| 2 | `enduser.id` | Whoever sets it through `OTEL_RESOURCE_ATTRIBUTES`; Anthropic suggests it for Claude Code with an API key or in a cloud |
| 3 | `cursor.user.email` | Cursor |
| 4 | `user.account_uuid`, `user.account_id`, `cursor.user.account_id` | Claude Code signed in, Codex signed in with ChatGPT, Cursor |
| 5 | `enduser.pseudo.id` | Copilot CLI, a pseudonymous user id, only when GitHub has one for the account; often it sends none |
| 6 | `user.id` | Claude Code, an anonymous id per installation |
| 7 | `user.name` | Copilot CLI with `telemetry.capture.identity` on: the GitHub login |

A value names a member when it is the member's email or one of their **other ids**, ignoring case. An org manager adds other ids under _People_, _Other ids_, or with a [CSV import](/account/people#import), such as the claude.ai login a person signs in to Claude Code with, or an account id their agent reports. A member's own email always names them. One id names one member.

A message that names no member is on the person **no person**: never on whoever created the organization token, who did not run it. Reports show it as its own line, so cost per person and per team stays honest. _People_ lists the spend on _no person_ with each id it carried and the machines it came from, with a button to say whose it is. When a member gets one of those ids, by an invite, an import or an other id, the earlier messages that carry it move to them. Messages dated before the [cutoff](/account/cutoff) move only for someone who holds adjust.

### An id is a claim; a token for one person is proof {#claims}

Anyone who holds the organization token can send any `user.email`, including a colleague's, and the message lands on that colleague. The ids an agent sends are claims nobody checked. _People_ shows, for each member, the ids that named them and the machines they came from, and marks an id sent from several machines, so a laptop that claims someone else stands out. Ids a Claude apps gateway relayed with a [gateway token](#gateway-token) are marked _gateway sign-in_ instead.

Each message says how it found its person in the signal `person_by`: `token`, or the attribute that named the member, such as `user.email` ([Messages](/reference/api/messages#person-by)). When a token for one person arrives with another member's id, the messages stay on the token's person and _People_ lists the id under _Tokens for one person that named someone else_.

Where that matters, create an **organization token for one person** under _Settings_ > _Create a token_, and put that token, instead of the shared one, on the person's machine. Everything sent with it is theirs, whatever ids the agent sends, and from then on the shared token cannot name them ([below](#token-helper)). A token for one person on a shared machine puts everyone's use on that person.

Claude Code signed in through a [Claude apps gateway](#claude-apps-gateway) needs no token per person: relay it with a [gateway token](#gateway-token), and its sign-in names people who also have a token of their own for Codex or Copilot.

For many people at once, _Settings_ > _Tokens for each person_ makes a token for everyone who has none yet, or for the emails you paste (a list, or the text of a CSV file with an `email` column), and downloads a CSV file of `email,token` (or [`POST /api-tokens/for-people`](/reference/api/organization#person-tokens) while signed in). Your device management tool then writes each person's token to a file in their home folder, `~/.config/tokencontroller/token`, readable only by them, and puts one helper script on every machine, the same for everyone ([below](#token-helper)). The shared, enforced settings of each agent run that helper:

| Agent | How the shared settings read the person's token |
| --- | --- |
| Claude Code | `otelHeadersHelper` set to `/usr/local/bin/tc-otel-headers` in the managed settings, with `OTEL_EXPORTER_OTLP_HEADERS` left out |
| Codex CLI | `headers_helper` and the exporter together in `/etc/codex/requirements.toml`, or in the macOS MDM profile: see [Codex with a token for each person](#codex-per-person) |
| Copilot CLI | `telemetry.headersProvider` in the enterprise-managed telemetry policy or the user settings: see [Copilot with a token for each person](#copilot-per-person). Copilot runs the helper with only `HOME`, `PATH`, `PWD` and the temp folder variables, so a token in any other variable never reaches it |
| Gemini CLI | No helper: `GEMINI_TELEMETRY_OTLP_HEADERS="Authorization=Bearer …"` in the person's environment, which they can change or switch off ([not enforced](#gemini-cli)) |
| Cursor Enterprise | Not per person: Cursor sends from its own servers with one header |

Running it again after new people join makes tokens only for them. Only an org manager revokes a token for one person: the member sees it under _Settings_ but cannot revoke it, so their usage keeps arriving.

The downloaded file ends its lines in LF alone, so `cut -d, -f2` or `while IFS=, read -r email token` gives the token without a stray carriage return.

#### The helper script {#token-helper}

Put this script on each macOS or Linux machine as `/usr/local/bin/tc-otel-headers`, owned by an administrator and executable by everyone, and the shared organization token (for everyone, not for one person) in `/etc/tokencontroller/org-token`, owned by root and readable by everyone:

```sh
#!/bin/sh
# Prints a Token Controller token as an OTLP header: this person's,
# or the shared organization token until theirs arrives.
# The device management tool writes the person's token to
# ~/.config/tokencontroller/token and the shared one to
# /etc/tokencontroller/org-token.
for file in "$HOME/.config/tokencontroller/token" /etc/tokencontroller/org-token; do
  token=$(tr -d '\r\n ' 2>/dev/null < "$file")
  [ -n "$token" ] && break
done
[ -n "$token" ] || exit 1
printf '{"Authorization": "Bearer %s"}\n' "$token"
```

The agents run it at start and again about every 29 minutes, as the person, so `$HOME` is theirs. It reads a file, not a variable, because Copilot CLI gives the helper almost no environment. Test it once as the person with `sh /usr/local/bin/tc-otel-headers`: it prints `{"Authorization": "Bearer tc_org_…"}`.

On a machine the person's token has not reached yet, such as a new hire's laptop, the helper sends the shared token instead. That usage is not lost: it lands on the email the agent sends, or on _no person_, where _People_ shows the machine it came from. Under _Settings_ > _API tokens_, _Never used_ lists the people whose token has not sent anything yet. When the helper prints nothing, because neither file is there, the agent exports nothing: Codex says `OTel headers helper failed`, and Copilot only logs `OpenTelemetry headers provider is unavailable`.

The shared token never names a member who has a token of their own. The person's file is in their home folder, so they can delete it, and the helper then sends the shared token with whatever email their agent claims, maybe a colleague's. So a message sent with the shared token whose id names a member with their own token (made for them and not revoked) lands on _no person_, marked _claimed through the shared token_ in _People_ with the machine it came from, and with the signal `claim_refused` naming the attribute ([Messages](/reference/api/messages#person-by)). Such a message moves to them while their token stands only when an org manager says so with _This is_ under _People_; once the token is revoked, it moves at once. A [gateway token](#gateway-token) is the one exception: the gateway's sign-in names them. A member with no token of their own, such as a new hire before their token is made, is still named by their email. Make each person's token when their file goes out, not long before: until it arrives, their usage waits on _no person_ too.

A revoked token that a machine still sends is refused, and the agent may show nothing. _Settings_ > _API tokens_ lists it under _Revoked, still sent_ with the time of its last refused use, for 30 days, so you can find the machine whose file still holds it.

#### Codex with a token for each person {#codex-per-person}

Codex takes `headers` in `[otel]` as static text, so `Bearer ${TC_TOKEN}` arrives as written and the usage is refused. Use `headers_helper` instead. An administrator enforces it, with the exporter, in `/etc/codex/requirements.toml`, where nobody can change it:

```toml
[otel]
log_user_prompt = false
headers_helper = "/usr/local/bin/tc-otel-headers"
exporter = { otlp-http = {
  endpoint = "https://app.tokencontroller.com/api/v1/ingest/otlp/v1/logs",
  protocol = "binary"
}}
```

On macOS the same TOML can go into the MDM profile instead, base64-encoded as `requirements_toml_base64` in the domain `com.openai.codex`. The helper and the exporters that use it must be in the same requirements layer, the system file or the MDM profile; leave `headers` out. See OpenAI's [managed configuration](https://developers.openai.com/codex/enterprise/managed-configuration), "Managed collector credentials".

A single user without device management can put the same `[otel]` block in their own `~/.codex/config.toml`. They can also remove it there.

#### Copilot with a token for each person {#copilot-per-person}

Set `telemetry.headersProvider` in the enterprise-managed settings, together with `enabled` and `endpoint` in the same `telemetry` block. Copilot CLI refuses to start, on every machine that gets the file, when a managed `headersProvider` has no `endpoint` beside it (`Managed headersProvider requires telemetry.endpoint in the same block`):

```json
{
  "telemetry": {
    "enabled": true,
    "endpoint": "https://app.tokencontroller.com/api/v1/ingest/otlp",
    "capture": { "identity": true },
    "headersProvider": {
      "path": "/bin/sh",
      "args": ["/usr/local/bin/tc-otel-headers"]
    }
  }
}
```

`capture.identity` makes Copilot send the GitHub login as `user.name` and the machine's name, so a message on _no person_ shows where it came from; leave it out and _People_ shows Copilot's messages with no id from a machine _not named_.

Managed telemetry settings win over each machine's settings and its environment, so the managed `endpoint` replaces `OTEL_EXPORTER_OTLP_ENDPOINT` and a person cannot switch it off. Copilot takes the whole `telemetry` block from one managed source and merges nothing into it: put every telemetry setting you want, such as `capture.identity`, in this block (see GitHub's [enterprise-managed settings reference](https://docs.github.com/en/copilot/reference/enterprise-administrators/enterprise-managed-settings)). A person can try the same block in their own user settings first.

Where there is no server-managed policy, Copilot CLI reads the managed settings from a file on each machine:

| System | File |
| --- | --- |
| Linux | `/etc/github-copilot/managed-settings.json` |
| macOS | `/Library/Application Support/GitHubCopilot/managed-settings.json` |
| Windows | `%ProgramFiles%\GitHubCopilot\managed-settings.json` |

On Linux and macOS the file must be a regular file owned by root, not a symbolic link, and not writable by group or others. Copilot CLI rejects any other file, and then **refuses to start** ("Copilot will not start until the managed policy can be resolved"), it does not skip it. See GitHub's [deploy managed settings](https://docs.github.com/en/copilot/how-tos/administer-copilot/manage-for-enterprise/use-managed-settings/deploy-managed-settings).

<div class="note"><b>One wrong mode stops Copilot on every machine.</b> A device management script that writes the file with mode <code>0664</code>, or as another user, takes Copilot CLI down everywhere it runs. Install the file in one step with the owner and mode set:<br><code>sudo install -D -o root -g root -m 0644 managed-settings.json /etc/github-copilot/managed-settings.json</code><br>On macOS, where root's group is <code>wheel</code>: <code>sudo mkdir -p "/Library/Application Support/GitHubCopilot" && sudo install -o root -g wheel -m 0644 managed-settings.json "/Library/Application Support/GitHubCopilot/managed-settings.json"</code>. To fix a file already in place: <code>sudo chown root:root /etc/github-copilot/managed-settings.json && sudo chmod 0644 /etc/github-copilot/managed-settings.json</code> (<code>root:wheel</code> on macOS). Check it with <code>ls -l</code>: <code>-rw-r--r-- root root</code>.</div>

Device management can deliver the same settings without a file, on macOS and Windows (GitHub's [deploy managed settings](https://docs.github.com/en/copilot/how-tos/administer-copilot/manage-for-enterprise/use-managed-settings/deploy-managed-settings)). Such values win over server-managed settings and the file. Every value is a string, and an object is written as JSON text:

| System | Where |
| --- | --- |
| macOS | Forced managed preferences for the preference domain `com.github.copilot`, in a configuration profile |
| Windows | String (`REG_SZ`) values under `HKEY_LOCAL_MACHINE\SOFTWARE\Policies\GitHubCopilot` |

Since Copilot takes the whole `telemetry` block from one source, set one value named `telemetry` to the block above as JSON text. On Windows, an administrator's PowerShell can write the value, or the file, without device management. The helper above is a shell script: on Windows, point `path` at a program of your own that prints the same JSON.

```powershell
# As a value under the policy key
$block = Get-Content -Raw .\telemetry.json   # the "telemetry" object alone, as JSON
New-Item -Path 'HKLM:\SOFTWARE\Policies\GitHubCopilot' -Force | Out-Null
New-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\GitHubCopilot' -Name telemetry -PropertyType String -Value $block -Force

# Or as the file
New-Item -ItemType Directory -Force "$env:ProgramFiles\GitHubCopilot" | Out-Null
Copy-Item .\managed-settings.json "$env:ProgramFiles\GitHubCopilot\managed-settings.json" -Force
```

Under `%ProgramFiles%` only administrators can change the file, so a person cannot edit it. Linux has no such values; use the file there.

`path` is run directly, not through a shell, and a repository's settings never set it (see GitHub's [OpenTelemetry reference](https://docs.github.com/en/copilot/reference/enterprise-administrators/opentelemetry-reference) and `copilot help monitoring`). Leave `OTEL_EXPORTER_OTLP_HEADERS` out; the helper's headers win over it anyway. On Copilot Business without a GitHub Enterprise account, server-managed settings are not available: deploy the same settings with your device management tool or as a file ([GitHub: managed settings for Copilot Business](https://docs.github.com/en/copilot/how-tos/administer-copilot/manage-for-enterprise/use-managed-settings/copilot-business-only)).

### Sending the person's email {#send-email}

Each person's machine needs its own value. Set it in that person's environment, for example with your device management tool, or in a per-person managed settings file:

| Agent | Without a setting it sends | Set this per person |
| --- | --- | --- |
| Claude Code, claude.ai or Console sign-in | The email it is signed in with | Nothing, when that is the member's email. Otherwise add the login as an other id, or set `enduser.id` |
| Claude Code signed in through a [Claude apps gateway](#claude-apps-gateway) | The email from your identity provider | Nothing, when that is the member's email. Otherwise add it as an other id |
| Claude Code with an API key, Bedrock, Agent Platform or Foundry | No email | `OTEL_RESOURCE_ATTRIBUTES=enduser.id=m.ortner@kestrel.example` in the `env` of its managed settings file |
| Codex CLI with an API key | No email | `OTEL_RESOURCE_ATTRIBUTES=user.email=m.ortner@kestrel.example` in the environment |
| Gemini CLI with an API key or Vertex AI | No email | `OTEL_RESOURCE_ATTRIBUTES=user.email=m.ortner@kestrel.example` in the environment |
| Copilot CLI | Usually no id at all, so its messages are on _no person_. With `telemetry.capture.identity` on, the GitHub login as `user.name` | `OTEL_RESOURCE_ATTRIBUTES=user.email=m.ortner@kestrel.example` in the environment; or switch on `telemetry.capture.identity` and add each GitHub login as an other id once |
| Cursor Enterprise | The Cursor account's email | Nothing, when that is the member's email. Otherwise add it as an other id |

The value takes no spaces, quotes, commas or semicolons. Several attributes go in one variable, separated by commas.

<div class="note"><b>For administrators.</b> Claude Code reads a managed settings file deployed to each machine (see Anthropic's <a href="https://code.claude.com/docs/en/managed-settings">managed settings</a>); put the person's <code>enduser.id</code> in its <code>env</code>. Settings an owner sets in claude.ai reach every member alike. That is enough for people signed in to Claude Code with a Claude account: Claude Code then sends each person's own <code>user.email</code> by itself, so nothing per person is needed when that is their member email (add it as an other id when it is not). Claude Code skips claude.ai settings on Bedrock, Agent Platform and Foundry, and an API key sends no email; there, put the person's <code>enduser.id</code> in a managed settings file on their machine. A self-hosted <a href="#claude-apps-gateway">Claude apps gateway</a> replaces both: it delivers the managed settings and signs each person in with your identity provider. Codex lets an administrator enforce its telemetry settings in <code>/etc/codex/requirements.toml</code> or the macOS MDM profile, with the shared token or, through <code>headers_helper</code>, a token for each person (see <a href="#codex-per-person">Codex with a token for each person</a>); Gemini CLI reads a system settings file (<code>/etc/gemini-cli/settings.json</code> on Linux, <code>/Library/Application Support/GeminiCli/settings.json</code> on macOS, <code>C:\ProgramData\gemini-cli\settings.json</code> on Windows); Copilot CLI takes an enterprise-managed telemetry policy, which on Copilot Business without GitHub Enterprise comes from your device management tool or a file (<code>/etc/github-copilot/managed-settings.json</code> on Linux, <code>/Library/Application Support/GitHubCopilot/managed-settings.json</code> on macOS, <code>%ProgramFiles%\GitHubCopilot\managed-settings.json</code> on Windows; owned by root and writable by nobody else, see <a href="#copilot-per-person">Copilot with a token for each person</a>). Those files hold the ingest URL and token for everyone; the person's address still comes from their own environment. Codex, Claude Code and Copilot CLI hold to their managed settings; Gemini CLI's can be switched off by the person (<a href="#gemini-cli">not enforced</a>).</div>

## Resource attributes are signals {#tags}

Agents that read `OTEL_RESOURCE_ATTRIBUTES` (Claude Code, Codex CLI, Gemini CLI and Copilot CLI) can send a value with every message from everyone who gets the setting, for example with one managed settings file per team:

```sh
"OTEL_RESOURCE_ATTRIBUTES": "purpose=product"
```

A resource attribute arrives as a [signal](/attribute/rules#signals). When its name is one of your tag names, such as `purpose`, it is the sender's own assignment: it sets that tag on the message and wins over your rules. Any other name stays a signal that a rule can read. A person's team and department come only from their [attributes](/account/attributes): `team=web` from an agent stays a signal and never sets anyone's team. Resource attributes are the same for every session on a machine, so they suit a purpose or an environment, not features.

### Regions {#regions}

On Agent Platform and Azure a model costs more in a region than on the global endpoint, and the agents do not report where they ran. Send it as `cloud.region`, the OpenTelemetry name for it, so messages get the [regional price](/account/price-table#regions):

```sh
"OTEL_RESOURCE_ATTRIBUTES": "cloud.region=europe-west1"
```

Use the region Claude Code runs in on Agent Platform (its `CLOUD_ML_REGION`), or `eu` or `us` for an Azure OpenAI Data Zone deployment (Claude on Foundry costs the same in every region). Claude Code can send one model to another region than `CLOUD_ML_REGION` with that model's `VERTEX_REGION_CLAUDE_*` variable, such as `VERTEX_REGION_CLAUDE_HAIKU_4_5=us-east5` beside `CLOUD_ML_REGION=global` ([Anthropic: region configuration](https://code.claude.com/docs/en/google-vertex-ai#region-configuration)). That machine then calls two regions while `cloud.region` holds one, so that model's messages are priced at the region in `cloud.region`: global against regional differs by 10 percent, which the check shows as what no message explains. Keep every model of a machine on one region where the price matters. Join it to other attributes with a comma, such as `cloud.region=eu,purpose=product`.

## What telemetry sees, and what it does not {#sees}

Each model call in telemetry is one message: token counts by kind, model, person, repository, the provider where the agent reports it, and the ids of the session and message. Telemetry does not see the branch, the pull request or a summary. Organizations that only push telemetry get cost on projects, by a rule on the repository, and nobody submits anything. Adding the [mod](/collect/claude-code) or the [CLI](/collect/cli) puts cost on features, with the person's own check.

When telemetry and a session file describe the same model call, by session id and message id, it counts once. For Claude Code that message id is the API request id (`req_…`): telemetry sends it with every call, and the CLI submits it from the session file. Where the ids do not match, such as Codex telemetry, which gives a call no id of its own, calls are matched one by one on time, model and token counts, inside the same session whoever each source names, else inside one person's sessions of the same agent that overlap in time (never on _no person_, which may be anyone). Both received records stay; one message counts. The submitted copy keeps the provider and the attributes telemetry reported where the session file names none, so a merged call never loses its provider.

A session is one person's. Claude Code makes calls only telemetry sees, such as the session title, the mod's summary and quota checks. When the session's other messages name one person, such as the calls `tc` submitted, those calls are that person's too, also when they came on _no person_, and take the session's branch, working directory, repository and tags, so the rules put them where the session went. A session that names several people, or nobody, stays as it is.

On the hosted service, an organization takes in a limited number of [messages and received bytes per day](/plans#messages). Above it, the endpoint answers `429` and none of the batch's messages count.
