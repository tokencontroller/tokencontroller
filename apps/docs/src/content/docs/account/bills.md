---
title: "Bills and reconciliation"
description: "Connect Anthropic, OpenAI or a CSV bill, and the check on each bill's own range: bill equals the cost of its messages plus what no message explains."
---

When you use AI agents, you may get bills from more than one provider, or two bills from the same one, such as an API account and a seat plan. A bill is what a provider charged you under one contract over a date range: contract, first and last day, amount, currency. A metered contract, such as an API account, bills per use. A flat contract, such as a seat plan, bills its fee plus any extra usage. This page shows how to bring bills in and check each one against what your agents used.

## What is reconciled {#what}

| Provider | How to connect | The bill is | Figures are final |
| --- | --- | --- | --- |
| [Anthropic, Enterprise plan](#anthropic-enterprise), usage at API rates | Enterprise Analytics API key | The cost report at list price | About 30 days after the month ends |
| [Anthropic Console](#anthropic-console) or API keys | Console Admin API key, or the Console's [cost export](#console-export) as CSV | The Usage and Cost report, per workspace and day | When the month ends, or on upload |
| [OpenAI](#openai) API | OpenAI Admin key | The Costs API, per day, project and API key | When the month ends |
| Bedrock, Agent Platform, Foundry | The cloud's export as [CSV](#csv), or a connector on an Enterprise plan contract | The cloud's export | On upload |
| Anything else | [CSV](#csv), typed in by hand, or the [bills endpoint](/reference/api/bills#send) | That bill | On upload |
| Seat plans and chat, such as Claude Team, ChatGPT Business, Copilot Business, Cursor seats, Max or Pro | [Typed in](#manual) under a flat contract, with the fee and any extra usage | The plan's invoice | On entry |

## Connecting a provider {#connect}

All keys are added under _Bills_, _Connect_. A connected provider is pulled once a day for the last 62 days; _Pull now_ pulls at once. A pulled bill goes to the provider's only metered contract, or, while there is none or more than one, to a contract named after the provider, such as `anthropic`, which the first bill creates.

### Anthropic Enterprise {#anthropic-enterprise}

For organizations on Anthropic's Enterprise plan, billed for usage at API rates. The organization's primary owner creates an Enterprise Analytics API key in claude.ai under _Organization settings_, _API_, with the `read:analytics` scope. Anthropic's figures become final about 30 days after the month ends; until then the bill is marked not final.

### Anthropic Console {#anthropic-console}

For organizations that pay Anthropic per token through the Console or API keys. An organization admin creates an Admin API key (it starts with `sk-ant-admin`) in the Claude Console. Token Controller reads the Usage and Cost report, per workspace and day. Without an Admin key, upload the Console's [cost export](#console-export) instead.

### OpenAI {#openai}

For organizations that pay OpenAI for API usage. An organization owner creates an Admin key (it starts with `sk-admin-`) under _Organization settings_, _Admin keys_. Token Controller reads the Costs API.

### CSV {#csv}

Any bill can be uploaded as CSV, and this is the way for Bedrock, Google Cloud's Agent Platform (formerly Vertex AI) and Foundry. Under _Bills_, choose _Upload CSV_ and give the provider, the contract, first and last day, amount and currency (see the [bill fields](/reference/bill)), or upload the Anthropic Console's or a cloud's own cost export and the month it bills. You choose which kind of file it is; Token Controller never guesses the provider from the file. The upload shows what it read before anything is saved: each bill in the file, the contract it goes to, and, compared with what is there, whether it is a new bill, replaces the bill in force for that contract, or has the same figures. A file with a problem names the row and column and saves nothing.

#### The Anthropic Console's cost export {#console-export}

On the Claude Console's _Cost_ page, _Export_ downloads a CSV of the costs shown, by day, model, workspace and kind of usage. Under _Upload CSV_, choose _Anthropic Console cost export_ and the month, and upload the file as it is. Every cost in that month is the bill, in US dollars: tokens, web search, code execution and any kind the Console adds later. The list price beside it and a total row are left out, and credits come off. The bill goes to Anthropic's only pay-as-you-go contract, such as `anthropic-api`, else to a new one named `anthropic`; a seat plan never gets it. The _Usage_ page's export counts tokens and holds no money, so it is refused with that reason. Uploading the next export for the same month replaces the bill, and the same figures change nothing.

#### Claude bought through a cloud {#ccu}

Claude Platform on AWS and Claude in Microsoft Foundry are run by Anthropic and billed by the cloud, often as one line in Claude Consumption Units (CCU). One CCU is $0.01 of usage at Claude API rates, so the line is the cost of the month's messages at those rates, with no per-model breakdown. Upload the cloud's cost export as for Bedrock or Foundry: Token Controller counts a line as Claude when the billing entity is AWS Marketplace and the product or description names Claude or Anthropic, or, on Azure, when the product or publisher does. An Enterprise plan connector for Bedrock reads only services named `bedrock` by default; add a part of the service name as the cost export shows it, such as `claude`, to `TC_BEDROCK_SERVICES` (see [configuration](/self-hosting/configuration)), or it leaves the CCU line out. Foundry's default already includes `claude`.

Claude Code reports Bedrock, Agent Platform and Foundry as the provider of each message, but no provider Token Controller reads for Claude Platform on AWS yet; the route it sends stays a signal, `anthropic.provider`. Give those messages the AWS contract with a [rule](/attribute/rules#rule) on that signal, so the check counts them against the CCU line.

#### Provisioned throughput {#provisioned}

A cloud's cost export can hold provisioned throughput: Bedrock Provisioned Throughput, Agent Platform Provisioned Throughput (GSUs) or Azure OpenAI provisioned deployments (PTUs). It is a fixed fee for capacity, not usage by the token, so no message could explain it. Token Controller finds those lines by the word "provisioned" in the usage type, SKU or meter, and makes their sum the bill's `fee`; the rest of the bill is its `extra_usage`. Credits and discounts come off the extra usage first. The bill stays on the provider's metered contract, and its check says _metered + fixed fee_. It is [checked](#reconciliation) as fee plus on-demand usage: the cost of its messages minus the on-demand usage is what the provisioned throughput covered. When the messages come to less than the on-demand usage, as with a batch job or another app on the same account that sends no telemetry, the rest is what no message explains, as on any metered bill, and nothing is covered. Until you name the provisioned models (below), which messages ran on the provisioned capacity is not known, so the two are netted. A month without provisioned throughput is checked as metered, as before. Reports show the fee beside the cost, on the contract's row.

One cloud account often holds on-demand calls and calls of other models too, so the fee goes only to the messages of the models you provisioned. On the bill's card, under _Name models_, enter each provisioned model or deployment as your agents name it: the Bedrock provisioned model ARN, such as `arn:aws:bedrock:eu-central-1:111122223333:provisioned-model/kd-sonnet`, or the Azure deployment name. Reports then divide the fee over clients and people like a [seat plan fee](/report/reports#seat-fees), by their share of those messages' cost. Until you name one, or in a month with no message of those models, the fee stays on no one, as unassigned overhead. Named, their messages count as covered by the fee in the check, and only the other messages are set against the on-demand usage. The card warns of a thin base when those messages cost under 5 % of the fee. A second upload of the same export keeps the names.

The fee reaches only messages under the bill's contract. An agent that names no provider, such as Codex on an Azure deployment, sends messages that get no contract by themselves, because Token Controller never guesses the provider. When a named model has such messages in the bill's days, the card says how many and what they cost, and _Put them on_ adds an organization [rule](/attribute/rules#rule) after you confirm it: the signal `model` _is exactly_ the name, giving the bill's contract. The rule runs back over earlier messages too, and stays under _Rules_.

The same goes for on-demand deployments that bought no capacity, such as Codex on an Azure Data Zone deployment `gpt51-dz`, on any pay-as-you-go bill: when you priced the name under the bill's provider alone ([a name a cloud gives a model](/account/price-table#names)), the card names its messages with no contract and offers _Put them on_ as well. Until then, their cost is in no contract's row of the report, and Cost and fees comes out above your bills.

To see what the provisioned capacity was worth, price the provisioned model's name as the model it serves; see [Names a cloud gives a model](/account/price-table#names).

### By hand {#manual}

For a seat plan or any bill no API reports, choose _Add a bill_. Pick _Seat plan or subscription_ (a flat contract) or _Pay as you go_ (metered), then the provider. The provider's only contract of that kind is picked for you (a [Claude sign-in's contract](#sign-in) is never picked for you); otherwise name a new one, such as Claude Team or ChatGPT Business, and it is saved as `claude-team` or `chatgpt-business`. For a seat plan, give the plan fee and any extra usage; the bill is their sum. A bill in another currency is checked once the exchange rate of its last day, or of today while that day is still ahead, is known; until then it stands under the checks as not checked yet.

![The CSV upload: what the file holds, each bill against the bill in force, before anything is saved](/screens/17-upload-csv-bill.png)

## Restated bills and currency {#sources}

A provider can restate a bill. The new figure is a new bill event for the same contract and range; the old one is reversed and stays visible. A pull with the same figures changes nothing. A bill in another currency keeps its own amount and the exchange rate of its last day. Every check shows its figures in the organization's reporting currency, at the rate of the bill's last day, and the bill as invoiced beside it when the provider charged in another currency. So a Claude Team bill of €360 in an organization that reports in euros reads €360.00, and a Bedrock bill of $1,176.28 reads in euros with "Invoiced $1,176.28" under it. While the rate from US dollars to the reporting currency for that day is not known yet, the check is shown in US dollars and says so; the daily rate refresh brings the rate.

## Reconciliation {#reconciliation}

Each bill has one contract, and the check runs on the bill's own date range against the messages with the same contract:

| Contract | Check |
| --- | --- |
| Metered | Bill = cost of the messages with this contract in the range + what the bill has that no message explains |
| Flat | Bill = fee + extra usage. The cost of its messages minus extra usage is covered by the plan. |
| Metered, with a fee on the bill | Bill = fixed fee + on-demand usage, for a cloud's [provisioned throughput](#provisioned). Messages of the provisioned models named on the bill, and other messages beyond the on-demand usage, are covered by the fee; on-demand usage beyond the other messages is what no message explains. |

What no message explains is a line on the bill: usage in the provider's own chat app, or per-call fees the agent does not report. It must be zero or positive. Negative means a message is wrong: a wrong count, a wrong model, a price row that is too high, or a message under the wrong contract. Find it and reverse it.

Each check carries one word for where it stands: _no usage yet_ while no message has its contract, _N messages, not priced yet_ while every message it has is of a model with no price row, _balanced_, _covered_ when a fee paid for messages, _fee not known_, or _a message is wrong_. Part of a pay-as-you-go bill that no message explains, such as the provider's chat app, is normal and carries no word; when messages of the same provider have no contract yet, the check says _messages with no contract_, since some of that part may be theirs.

Beside a check you see the messages of the same provider that have no contract yet, and those whose contract came only from the provider having one contract, each when it holds money; at 0.00 the line is left out. How a message gets its contract is on the [data model](/reference/data-model#contract) page, and the [worked month](/concepts#month) checks three bills.

Claude Code run with an API key (no Claude sign-in) lands on your Anthropic API bill's contract by itself, even beside a Claude Team plan: a seat plan never pays for API-key usage. When _Same provider, no contract_ still holds money, such as a script that reports only its provider, an org manager chooses _Put these on_ the bill's contract under that line of a pay-as-you-go bill. It sets the contract on every session with such a message in the bill's days, as the [review list](/attribute/review#contract) does for your own sessions.

Under the checks, _Contracts_ lists every contract of the organization with its provider, whether it is metered or on a plan, a flat contract's fee per month (the contract's own, else the fee of its latest bill) and how that fee goes to clients.

## Seat plans and clients {#seat-fees}

If you work for clients or report by team, most of your AI bill may be seat plans: Claude Team, ChatGPT Business, Copilot or Cursor seats. Token Controller divides each month's fee over the work done under that plan that month:

| Seat plan `claude-team`, fee 200, March of the [worked month](/concepts#month) | Cost under the plan | Share of the fee |
| --- | ---: | ---: |
| Acme | 400 | 200.00 |
| No client | 0 | 0.00 |
| Total | 400 | 200.00 |

Each client gets the part of the fee that matches its part of the cost of the plan's own messages that month, at the price table. Only S1 ran under `claude-team`, so the 150 of Tom's work on the Anthropic API carries none of it. A Copilot seat plan's fee likewise goes only to the people and teams whose messages ran under it, never to someone who used only Gemini or Codex. Copilot's messages are priced at GitHub's own per-model rates (provider `github`, from GitHub's [models and pricing](https://docs.github.com/en/copilot/reference/copilot-billing/models-and-pricing)); a model GitHub does not list is [not priced yet](/account/price-table#missing), and until it has a price row its messages carry none of the fee. The same parts add up by project, person or team.

A client's share of a seat fee moves from month to month with the other clients' usage under the same plan: a quiet month for one client puts more of the fee on the others.

A plan with no messages of its own that month keeps its whole fee on one line with no client: unassigned overhead, which also shows that the seats sat idle. That is also where the fee of a plan used only for chat, such as ChatGPT Business, stays until you choose how to split it: fixed shares, or all usage (below). If a seat plan's check shows nothing covered although its seats were used by agents, its messages have not reached its contract: see [which contract a message gets](/reference/data-model#contract).

A plan used both for chat and by an agent, such as Claude Team (chat on claude.ai plus Claude Code), is measured only by the agent's messages, since chat never becomes a message. Fixed shares usually describe such a plan better.

When the usage a fee is spread over costs less than 5 % of the fee, the fee rests on a thin base: a few small runs decide where all of it goes, such as a Claude Team fee of 360 following 0.0032 of one person's Claude Code use. The bill's check, _Contracts_ (_thin base_), the _Change_ dialog and the report's line for the plan then say so. The split stays as you set it; if most seats are used for chat, choose _All usage_ or _Fixed shares_. On a plan already set to _All usage_, a thin base means all agent usage that month was small: _All usage_ still suits a chat-only plan, and _Fixed shares_, such as by headcount, give a steadier split.

If you would rather divide a plan by headcount or by agreement, choose _Change_ next to the contract and give fixed shares, such as Acme 60 % and Globex 40 %. Part of the fee may stay with you: the row _No client (internal)_ keeps its share on no client, such as Acme 70 % and 30 % for your own work. Shares may go by a tag such as client, or by an attribute such as team or department: Copilot seats shared by headcount, say, as web 60 % and platform 40 %, which a report by team then shows. The shares are whole percents that add up to 100, and they apply to every month from then on; reports as of an earlier date keep the earlier way. With the API, send `fee_shares` with the contract's terms ([Bills API](/reference/api/bills#contracts)).

For a plan used only for chat, whose seats send no messages Token Controller sees, choose _Change_ and _All usage_ instead: each month's fee then follows the cost of all messages that month, under any contract, as if the chat seats served all the work. It is a choice you make for the plan, never a fallback, so an idle agent plan still shows as unassigned overhead. With the API, send `"fee_follows_all_usage": true` with the terms; it cannot go with fixed shares.

The fee is shown beside the cost in [reports](/report/reports#seat-fees), never added into it, so the check of each bill stays as it is. Each plan's line there says what its fee was spread over, or that its shares are fixed.

### A Claude sign-in's contract {#sign-in}

When Claude Code runs signed in to a Claude organization, the [shipped sign-in rule](/attribute/rules#defaults) puts its messages under that sign-in's own metered contract, such as `anthropic-85249816`, and _Contracts_ marks it _Claude sign-in_. Messages sent with an API key never fall back onto it. No bill covers it, so until you say what it is, its usage counts on top of your bills; the Overview asks about it, above the figures and under _Checks_, while it holds usage. Choose _Name or send it_ to say what it is:

- **Another contract**, such as the Claude Team plan you typed in. Its messages move there, also before the cutoff, and the sign-in's contract goes. This adds an organization rule on `organization.id` under _Rules_; remove that rule to undo it.
- **A contract of its own.** Give it a name, such as "Claude Max of the design team". A bill for it then makes it a contract like any other.

![Bills and their checks: bill, cost of messages, what no message explains, per contract](/screens/06-bills-and-reconciliation.png)

## As of {#as-of}

A bill is an event like every other. A reconciliation as of the [cutoff](/account/cutoff) uses the bills and messages known then; a restated bill after the cutoff shows as of today and waits for an org manager to adjust it in.
