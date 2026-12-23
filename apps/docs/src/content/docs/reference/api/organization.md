---
title: "Organization and people"
description: "Settings, members and invites, grants, the cutoff, submissions and submit requests, API tokens, the price table with contract prices, and reversals."
---

One organization is one event log, one cutoff and one reporting currency. These endpoints are what an org manager and a people manager use to run it; most of them are made by a person in the web app, not by a token.

| Endpoint | What it does | Who |
| --- | --- | --- |
| `GET /organization`, `PATCH /organization` | The settings; change them. | Anyone; org manager, in the web app |
| `GET /organization/member-limit` | The member count and the plan's limit. | Anyone |
| `GET /members` | Everyone in the organization. | Anyone |
| `POST /members` | Invite someone by email. | Org manager, in the web app |
| `PATCH /members/{id}`, `DELETE /members/{id}` | Change a member's name, email, role, filters or other ids; remove a member. | Org manager, in the web app |
| `PUT /members/{id}/filters` | The filters a people manager's role is granted on. | Org manager, in the web app |
| `POST /members/{id}/invite` | Send the invite mail again. | Org manager, in the web app |
| `POST /members/invites` | Send the invite of everyone invited who was never sent one. | Org manager, in the web app |
| `POST /members/import` | Invite people and set their attributes and other ids from a CSV file. | Org manager, in the web app |
| `GET /telemetry-people` | Spend on no person with the ids it carried, the spend that carried none, and the ids that named members. | Org manager |
| `POST /telemetry-people/this-is` | Say whose an id on no person is: its messages move to them. | Org manager, in the web app |
| `GET /grants`, `POST /grants` | The grants in force; hand a capability to someone for a filter inside your own. | Anyone sees their own; grant on the filter, in the web app |
| `GET /cutoff`, `POST /cutoff` | The cutoff; move it. | Anyone; org manager, in the web app |
| `GET /submissions`, `POST /submissions` | Submissions you may see; submit your messages since your last submit. | Anyone, for themselves |
| `POST /submissions/{id}/approve`, `/reject` | Approve, or reject with a reason. | Approve on a filter its messages are in, in the web app |
| `GET /submit-requests`, `POST /submit-requests` | The open requests to submit; ask everyone to submit by a day. | Anyone; org manager, in the web app |
| `GET /api-tokens`, `POST /api-tokens`, `DELETE /api-tokens/{id}` | Your tokens; create one; revoke one. | Anyone for their own, in the web app |
| `GET /api-tokens/refused` | Revoked tokens still sent after they were revoked, in the last 30 days. | Anyone for their own, org manager for all |
| `POST /api-tokens/for-people` | An organization token for each of many members at once. | Org manager, signed in |
| `POST /api-tokens/{id}/hand-over` | Move a service token to another member. | Its owner or an org manager, in the web app |
| `GET /price-table`, `POST /price-table/rows`, `POST /price-table/same-as` | The rows in force; add a row of your own or a contract's own price; price a name a cloud gives a model as a model the table has. | Anyone; org manager, in the web app |
| `GET /price-connections`, `POST /price-connections`, `DELETE /price-connections/{id}` | Claude Code's managed settings: the connection with its groups and clashes; connect with an Admin API key, a contract and an attribute name; disconnect. See [Price table](/account/price-table#claude-code). | Org manager, in the web app |
| `PUT /price-connections/{id}/groups/{group_id}`, `POST /price-connections/{id}/import` | The attribute value for one RBAC group; read the settings now. | Org manager, in the web app |
| `POST /reversals` | Reverse any event by id. | Whoever recorded it, whoever holds its capability on its filter, or an org manager |

## Organization {#organization}

```json
{
  "id": "6b657374-0000-4000-8000-000000000001",
  "name": "Kestrel Digital",
  "slug": "kestrel",
  "reporting_currency": "USD",
  "approval": true,
  "sign_in_domains": ["kestrel.example"],
  "keep_content_text": false,
  "sends_telemetry": true,
  "cutoff": "2026-02-28",
  "created_at": "2026-02-01T08:50:00Z"
}
```

`PATCH /organization` takes any of `name`, `reporting_currency`, `approval`, `sign_in_domains` and `keep_content_text`; fields left out stay. `keep_content_text` (default `false`) keeps prompts, responses, tool output and file contents in the [received records](/reference/api/messages#received-records); the log never holds them, and no screen shows them. `approval` says whether submissions need approval. `sign_in_domains` limits magic-link sign-in to these email domains; empty means any. `slug` is used in invite links. `cutoff` is the cutoff in force, `null` until one is set. `sends_telemetry` is `true` once the organization has an organization token in force or telemetry has arrived; invites then default to telemetry (below). See [Organization settings](/account/organizations#settings).

`GET /organization/member-limit` answers `{"members": 5, "member_limit": 150, "message": null}`; `members` counts everyone invited or joined who has not left, `member_limit` is `null` where there is none, as on the open edition, and `message` is what an invite past the limit is refused with. See [Plans and limits](/plans#members).

## Members {#members}

```http
POST /api/v1/members

{ "name": "Mara Lind", "email": "mara@kestrel.example", "role": "agent_manager", "attributes": { "team": "web" }, "setup": "telemetry" }
```

`role` is `agent_manager` (the default), `people_manager` or `org_manager`; a people manager also takes `filters`, at least one, the filters their role is granted on, such as `[{"team": "web"}]`. `setup` says what the invite mail asks of them: `telemetry` (nothing to install, their agents send through your managed settings) or `install` (install tc and the Claude Code mod); left out, `telemetry` when `sends_telemetry` is `true`, else `install`. `201`:

```json
{
  "member": {
    "id": "7f1c4e2a-…",
    "email": "mara@kestrel.example",
    "name": "Mara Lind",
    "role": "agent_manager",
    "attributes": { "team": "web" },
    "filters": [],
    "other_ids": [],
    "status": "invited",
    "invited_at": "2026-02-01T09:20:00Z",
    "invite_sent_at": "2026-02-01T09:20:01Z",
    "invite_link_shown_at": null,
    "joined_at": null
  },
  "invite_url": "https://app.tokencontroller.com/i/kestrel-4f2a9c1e7b03",
  "no_mail_server": false
}
```

The person gets the link by mail; `tc connect` takes it too. `no_mail_server` is `true` on a self-hosted service without `TC_SMTP_URL`: no mail went out, so pass the link on yourself. `invite_url` is then a sign-in link for the person (`/api/v1/sign-in/link?token=…`), which signs them in once, within 7 days, as that member of this organization only; each answer makes a new one and ends the last, and signing in or `DELETE /members/{id}` ends it too. `409` when the address is already a member or the member limit is reached. `GET /members` lists everyone in the `member` shape; `status` is `invited`, `joined` or `removed`, and `attributes` are theirs today. `invite_sent_at` is when their invite was last mailed, `null` when it never was, such as after an import without invites or with no mail server. `invite_link_shown_at` is when an org manager was last shown their link because there is no mail server (an invite or `POST /members/{id}/invite`); such a person counts as invited, and `POST /members/invites` and an import leave them out. `POST /members/{id}/invite` sends it again with the same `setup` as before. `POST /members/invites` with `{"setup": "telemetry"}` (or `install`, or `{}` for the default) mails the invite of everyone who is `invited` with no `invite_sent_at` and no `invite_link_shown_at`, and answers `{"sent": 200, "not_sent": 0, "no_mail_server": false}`; `not_sent` counts mails the mail server refused, or all of them when there is no mail server. `PATCH /members/{id}` changes `name`, `email`, `role`, `filters` or `other_ids`; a new role or new filters replace the grants the old ones gave. `other_ids` replaces the member's other ids, up to 20 emails or account ids their agents may report, such as `["mara.home@example.com"]`; telemetry that names one of them is theirs ([who a message belongs to](/collect/telemetry#person)). They come back lowercased; `[]` removes them, `409` when one already names another member. `DELETE /members/{id}` removes a member: they can no longer sign in, their past messages keep them as their person, and their service tokens wait for a new owner. `409` when the organization would have no org manager left.

### Telemetry's people {#telemetry-people}

`GET /telemetry-people` answers what telemetry said about people:

```json
{
  "currency": "USD",
  "no_person_messages": 12,
  "no_person_cost": "11.45",
  "no_person_not_priced": 2,
  "no_person_claims_refused": 0,
  "no_person": [
    { "attribute": "user.email", "id": "mei.lin@fernhill-old.example", "messages": 9, "cost": "8.20", "not_priced": 0, "hosts": ["mei-mbp"], "last_at": "2026-12-03T10:12:00Z", "claim_through_gateway": false }
  ],
  "no_id": [
    { "agent": "codex-cli", "host": "build-01", "messages": 3, "sessions": 2, "cost": "3.25", "not_priced": 0, "last_at": "2026-12-03T09:40:00Z" },
    { "agent": "copilot-cli", "host": "vm", "messages": 2, "sessions": 1, "cost": "0.00", "not_priced": 2, "last_at": "2026-12-03T09:44:00Z" }
  ],
  "claimed": [
    { "person": "mei@fernhill.example", "attribute": "user.email", "id": "mei@fernhill.example", "through_gateway": false, "messages": 40, "hosts": ["arjun-mbp", "mei-mbp"] }
  ]
}
```

Costs are in `currency`: the reporting currency, each message at the rate of its month's last day, as that month's report shows it, or US dollars while one of those rates is missing. `no_person` lists the ids the messages on _no person_ carried, most messages first. A message counts once, under the first id it carried in lookup order, so the rows add up to `no_person_messages`; its other ids are in `also`, as `attribute=id`, and any of them still claims it. `hosts` are the machines the agent named (`host.name`). Giving a member one of those ids (`PATCH /members/{id}` with `other_ids`, an invite or an import) moves the messages that carry it to them; before the cutoff only for someone with adjust. `POST /telemetry-people/this-is` does it as an org manager's choice, also for a member with a token of their own (below). `no_id` groups the messages on _no person_ that carried no id at all by agent and machine (`host` is `null` when the agent named none); no id can claim them. `claims_token_holder`, on a `no_person` row, is the email of a member with an organization token of their own whom the messages' ids name: sent with the shared token, which cannot name a member with a token of their own ([telemetry](/collect/telemetry#token-helper)); such messages move to them only by `POST /telemetry-people/this-is` while that token stands, and at once when it is revoked. `claim_through_gateway` is `true` when that claim came with a gateway token as an id its sign-in does not set, such as `enduser.id`, and `false` through the shared token. `no_person_claims_refused` counts the messages on _no person_ that name such a member, by the rule the import preview's `stay_claimed` uses; the rest name no member at all. A message matched to another source's record of the same call counts there and not here, as in reports. `not_priced` counts the messages with no cost figure yet ([not priced yet](/account/price-table#missing), or a count error); they add nothing to `cost`, so a row whose messages are all not priced has a `cost` of `0.00` that the web app shows as _not priced yet_. `claimed` lists the ids by which telemetry named each member, which nobody checked; messages sent with an organization token for one person are not in it. `through_gateway` is `true` on the `user.email` and `user.id` a Claude apps gateway relayed with a [gateway token](/collect/telemetry#gateway-token): its sign-in set them, and they are listed apart from the same id sent another way. See [People](/account/people#no-person).

```http
POST /api/v1/telemetry-people/this-is

{ "attribute": "user.email", "id": "pat.k@gmail.example", "person_id": "7f1c4e2a-…" }
```

Says whose an id on _no person_ is, as _This is_ on People does. Every message on _no person_ that carries the id under `attribute` (case aside) moves to the member, also when they hold an organization token of their own: an org manager's choice, which the shared token cannot make. Messages dated before the cutoff move only for someone with adjust. The id joins the member's other ids when no member has it yet. `200`:

```json
{ "person": "omar@fernhill.example", "moved": 4, "before_cutoff": 0, "id_saved": true }
```

`id_saved` is `false` when the id names another member already, cannot be an other id (it has a space) or the member has 20. Shared-token messages that send the id later follow the usual rule: they stay on no person while the member holds a token of their own. `400` for an `attribute` telemetry does not name people by; `404` for no such member.

### Import from a CSV file {#import}

```http
POST /api/v1/members/import

{ "csv": "email,name,team,other_ids\nmei@fernhill.example,Mei Lin,data,mei-gh\n", "preview": true }
```

`csv` is the file's text, with the columns on [People](/account/people#import). `preview` (default `false`) only checks the file. `send_invites` (default `true`) emails each new person their invite, and each member in the file who was invited and never sent one; `setup` works as for an invite. `columns` reads a column as an attribute of another name, such as `{"org unit path": "team"}`, by the column's name as `left_out_columns` gives it; a value that is a path, such as `/Engineering/Data`, is read as its last part. `200`:

```json
{
  "rows": [
    {
      "line": 2,
      "email": "mei@fernhill.example",
      "name": "Mei Lin",
      "role": "agent_manager",
      "attributes": { "team": "data" },
      "other_ids": ["mei-gh"],
      "outcome": "invite",
      "error": null,
      "moves": 3
    }
  ],
  "invited": 1,
  "updated": 0,
  "uninvited": 0,
  "invites_sent": 0,
  "new_values": ["team: data"],
  "errors": 0,
  "moves": 3,
  "imported": false
}
```

`outcome` is `invite`, `update`, `unchanged` or `error`, with the reason in `error`; `line` counts the header as line 1. `new_values` are the attribute values the import adds; a value that differs from one on record, or from an earlier row's, only in case is read as that one. `uninvited` counts the members on record in the file who were invited and never sent the invite; `invites_sent` counts the invites the import mailed. `moves` counts the messages on _no person_ whose ids name the row's person, by the rule the move itself uses, and that move to them when the import is written; `stays` counts those that name them and stay on no person. The top-level `moves` counts each message once; `stay_claimed` counts the messages claimed through the shared token on someone with a token of their own, and `stay_before_cutoff` those dated before the cutoff when you hold no adjust. A directory's user export (Google Workspace, Microsoft Entra) is read by its own column names: its columns that are no attribute name are left out and listed in `left_out_columns`, and `inactive` counts the suspended, archived or disabled accounts left out. Without `preview`, a file with any error is refused with `400`, which names the first line, and nothing is written. `400` also for a column that is no attribute name of the organization in a file that is no directory export, a file without an `email` column, a `columns` entry naming a column the file lacks or an attribute that is a column already, or more than 1,000 rows; `409` when the new people would pass the member limit.

## Grants {#grants}

A grant is (person, capability, filter). Roles give grants too; `POST /grants` hands one out by itself.

```http
POST /api/v1/grants

{ "person": "tom@kestrel.example", "capability": "view", "filter": { "client": "acme" } }
```

`capability` is `view`, `assign`, `approve`, `plan` or `grant`; record is everyone's, and adjust belongs to org managers. The filter must lie inside one you hold grant on. `201`:

```json
{
  "id": "grt_41ab…",
  "person": "tom@kestrel.example",
  "capability": "view",
  "filter": { "client": "acme" },
  "from_role": false,
  "recorded_at": "2026-03-02T10:00:00Z"
}
```

A new grant for the same person and capability supersedes the old one; reversing the `id` takes it away. `GET /grants` lists the grants in force: everyone sees their own, whoever holds grant on a filter sees the grants inside it, org managers see all. `person=tom@kestrel.example` keeps one person's. See [Grants and roles](/account/roles).

## Cutoff {#cutoff}

```json
{
  "cutoff": "2026-02-28",
  "frozen_as_of": "2026-02-28T00:00:00Z",
  "event_id": "cut_8e7d…",
  "moved_by": "nadia@kestrel.example",
  "moved_at": "2026-03-03T08:00:00Z"
}
```

`cutoff` is `null` when none was set: every figure is live. `POST /cutoff` with `{"cutoff": "2026-03-31"}` moves it; moving it back is allowed, and a day after today gets `400`. Figures as of the cutoff never change on their own; events dated before it need adjust. A rule or a contract assignment may still set a contract on messages before it, since figures as of the cutoff stay as they were. See [Cutoff](/account/cutoff).

## Submissions {#submissions}

A submit is a person confirming their own messages since their last submit, up to a day.

```http
POST /api/v1/submissions

{ "to": "2026-03-31" }
```

`to` defaults to today and cannot be later. `201`, here Mara's first submit, which starts at her first message:

```json
{
  "id": "sub_2d9e…",
  "person": "mara@kestrel.example",
  "from": "2026-03-04",
  "to": "2026-03-31",
  "status": "submitted",
  "reason": null,
  "messages": 2,
  "cost": "700.00"
}
```

An empty submit says there was nothing to add. When the day is already inside a submission of yours and messages of yours arrived there since, or a split on one of your sessions there changed, that window is submitted again: its `status` goes back to `submitted`, so an approval starts over. `409` when you already submitted up to that day and nothing arrived or changed since. `GET /submissions` lists your own and those with messages inside a filter you view; `person=` keeps one person's. `POST /submissions/{id}/approve`, and `/reject` with `{"reason": "wrong client"}`, set `status` to `approved` or `rejected`; a rejected submission goes back to its person's [review list](/attribute/review), and its days are open to submit again. Approving needs approve on a filter the messages are in, never your own. See [Submit](/account/submit).

`POST /submit-requests` with `{"until": "2026-04-03", "message": "March figures go to finance on Friday"}` asks everyone to submit by a day; each person who has not submitted gets one email. `GET /submit-requests` lists the open requests with `id`, `requested_by`, `requested_at`, `until`, `message` and `done`, whether you have submitted up to the request's day.

## API tokens {#api-tokens}

```http
POST /api/v1/api-tokens

{ "kind": "service", "name": "review bot" }
```

`kind` is `service`, `read` or `organization`; anyone creates service and read tokens for themselves, only an org manager the organization token. An organization token may take `person_id`, a member: it is then for that person (`pins_person: true`, and `person_id` is theirs), and all telemetry sent with it is theirs, whatever ids the agent sends ([a token for one person](/collect/telemetry#claims)). `400` for `person_id` on another kind or someone who is not a member. An organization token for everyone may take `"gateway": true`: a [gateway token](/collect/telemetry#gateway-token) that only a Claude apps gateway holds, whose relayed `user.email` and `user.id` name a member also when they have a token of their own. `400` for `gateway` on another kind or with `person_id`. `201`, the only time the secret is shown:

```json
{
  "id": "3d0a9c51-…",
  "kind": "service",
  "name": "review bot",
  "shown_prefix": "tc_svc_3f9a",
  "person_id": "9b4d…",
  "needs_owner": false,
  "pins_person": false,
  "gateway": false,
  "created_at": "2026-02-10T11:00:00Z",
  "last_used_at": null,
  "token": "tc_svc_3f9a…"
}
```

Tokens are created only with a signed-in session (the web app's `tc_session` cookie), never with another token: a `tc_org_…` token sits on every machine and only sends telemetry, so it gets `401`.

### A token for each person {#person-tokens}

```http
POST /api/v1/api-tokens/for-people

{ "emails": ["mei@larchwood.example", "tomas@larchwood.example"], "name": "laptop" }
```

Makes one organization token for one person per member, as `POST /api-tokens` does with `person_id`. Without `emails`, it is for every member who has no organization token of their own yet, so running it again after new people join makes tokens only for them. `name` defaults to `telemetry`. `400` names every address that is not a member, and nothing is created; one request makes up to 1,000 tokens. Org managers only. `201`:

```json
{
  "created": [
    { "email": "mei@larchwood.example", "id": "7c1e…", "kind": "organization", "name": "laptop", "shown_prefix": "tc_org_51ab", "person_id": "2f9d…", "needs_owner": false, "pins_person": true, "gateway": false, "created_at": "2026-12-17T09:00:00Z", "last_used_at": null, "token": "tc_org_51ab…" }
  ],
  "skipped": []
}
```

`skipped` lists the members left out because they already had one. Under _Settings_, _Tokens for each person_ does the same and downloads the tokens as a CSV file with the columns `email,token`.

`GET /api-tokens` lists your tokens without their secrets, or every token in the organization for an org manager, CLI tokens (`kind: "cli"`) included. `needs_owner` is set when the person left: the token's entries show as an error until `POST /api-tokens/{id}/hand-over` with `{"person_id": "…"}` gives it a new owner, and only future entries follow. `DELETE /api-tokens/{id}` revokes a token, `204`. An organization token, also one made for one person, is revoked only by an org manager; anyone else gets `403`, so a member cannot stop their own telemetry from arriving. `GET /api-tokens/refused` lists revoked tokens that were sent again after they were revoked, in the last 30 days, with `revoked_at` and `last_refused_at` (noted at most once a minute), most recent first: a machine whose settings or token file still hold it. See [The person of a message](/account/roles#person).

## Price table {#price-table}

```http
GET /api/v1/price-table?provider=anthropic&model=claude-sonnet-4-5&as_of=2026-03-31
```

```json
{
  "as_of": "2026-03-31T23:59:59.999999999Z",
  "rows": [
    {
      "id": "prc_5f6a…",
      "provider": "anthropic",
      "model": "claude-sonnet-4-5",
      "kind": "input",
      "price_per_million": "10",
      "valid_from": "2026-01-01",
      "source": "organization",
      "contract": null,
      "recorded_at": "2026-02-01T09:00:00Z"
    }
  ]
}
```

The example organization prices each of its models with one row of its own, so the worked month costs the same on every instance. Rows are sorted by provider, model, `valid_from` and kind. `source` is `managed` (ids `prm_…`) or `organization` (ids `prc_…`); the organization's row wins over a managed row with the same provider, model, kind and `valid_from`. `price_per_million` is in US dollars, written in full without trailing zeros, such as `"0.3"`. `contract` names the contract whose own price this is: such a row counts for that contract's messages only and wins over the rows for every contract from the same source. An `organization` row wins over an `imported` one whatever their contracts.

`POST /price-table/rows` takes `provider`, `model`, `kind`, `price_per_million` and `valid_from`, and optionally `contract`:

```http
POST /api/v1/price-table/rows

{ "provider": "anthropic", "model": "claude-sonnet-4-5", "kind": "input", "price_per_million": "9", "valid_from": "2026-04-01", "contract": "anthropic-api" }
```

`provider` is one the price table names rows under: `anthropic`, `openai`, `google`, `aws_bedrock`, `gcp_vertex`, `azure_foundry`, `github`, `cursor` or `other`. `kind` is any token kind, such as `input`, `output`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h` or `reasoning`. `contract` must be a contract on record with the same provider. `201` with the row; `409` when the same row is already in force. A wrong row is reversed by its `id`; managed rows cannot be reversed. The columns are on [Price tables](/reference/pricing-tables).

`POST /price-table/same-as` prices a name a cloud gives a model, such as a Bedrock application inference profile ARN or an Azure deployment name, as a model the table has under the same provider:

```http
POST /api/v1/price-table/same-as

{ "provider": "aws_bedrock", "model": "arn:aws:bedrock:eu-central-1:111122223333:application-inference-profile/kd7shop", "same_as": "eu.anthropic.claude-sonnet-4-5-20250929-v1:0" }
```

`201` with the rows it added: one of your own for the name for every token kind and valid-from date of the model's rows, at the price that counts for every contract on that day, and the same for its long prompt, regional and tier rows (`above_200k/<model>` becomes `above_200k/<name>`, `eu/<model>` becomes `eu/<name>`, `batch/<model>` becomes `batch/<name>`; see [Long prompts](/reference/pricing-tables#long-prompts)). So a message under the name with `cloud.region` costs what the model costs in that region. They are ordinary rows, so a later price change of the model does not move them; reverse them by their `id`. `400` when the model has no prices under the provider; `409` when the name already has them. See [Names a cloud gives a model](/account/price-table#names).

## Reversals {#reversals}

```http
POST /api/v1/reversals

{ "event_id": "spl_0c3a…" }
```

`201` with `id`, the reversal's own event id (`rev_…`), and `event_id`. The event stays in the log and stops counting; a reversed split leaves the earlier split, or the rules, in force again, and a reversed contract assignment lets the message find its contract again. `dated` dates the reversal; before the cutoff that needs adjust. `409` when the event is already reversed, for a reversal itself (record the event again instead), and for a managed price row. Whoever recorded the event, whoever holds the capability it took on its filter, or an org manager may reverse it; a service token may reverse what it recorded. A saved report is removed the same way, by its `rpt_…` id; the answer then gives that id as both `id` and `event_id`.
