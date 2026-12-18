---
title: "Reading reports"
description: "Every report is the cost of a filter over a date range, as of a date: grouping by any tag or attribute name, partitions against overlapping filters, labels, cost on a plan, messages not priced yet, and the finance report."
---

Every report is one number computed one way: the cost of a filter over a date range, as of a date. A filter is any set of tags and attributes, so a report shows cost by person and team, by client, project and feature, or by any tag, such as cost per purpose for `client: acme`.

## The one formula {#formula}

| | |
| --- | --- |
| Cost of a filter over a date range | the sum, over every split whose full tag set contains the filter and whose message falls in the range, of fraction × message cost |

The full tag set is the split's own tags with their defaults (feature brings project, project brings client) and the person's attributes with theirs (team brings department). Nothing else is ever summed. Plans and deviations read this same number; see [Deviation and forecast](/report/deviation).

## Grouping {#grouping}

Group a report by any tag name or attribute name: `project`, `feature`, `client`, `contract`, `team`, `department`, `person`, or by agent harness, agent name, model or day. For one name, the values partition the total: cost per project adds up to the filter's cost, with one line for splits that have no value. In the [worked month](/concepts#month) every grouping of the same 950 adds up: Mara 700 and Tom 250; Shop 800 and none 150; team web 950. By model, a row is a model at one provider's price: the same model from OpenAI, through GitHub Copilot, and from an agent that names no provider are three rows, side by side under the model's name, each with its provider beneath. The CSV keeps the key as `provider/model`.

Filters on different names overlap: `team: web` and `project: shop` can count the same money. Add up lines within one grouping, never across two reports. Each line is rounded to the cent on its own, so the lines can miss the total by a few cents; the total adds up the exact costs, and the report says so under the table. The CSV download has the figures as the page shows them, rounded to the cent; the API's `amount_exact` has every digit.

## Labels {#labels}

Grouping by label splits cost into direct (a feature), project work (a project, no feature) and organization overhead (no project). In the worked month: 700, 100 and 150. Every split keeps its person, so organization overhead is never nobody's.

## On a plan {#on-a-plan}

Reports show cost at the [price table](/account/price-table), also for messages under a flat contract such as a seat plan, whose fee already paid for them. So that the two are never mixed up, a cost report shows the total split by the kind of contract its messages ran under:

| From the worked month | Cost |
| --- | ---: |
| On a plan: `claude-team`, flat | 400 |
| Metered: `anthropic-api`, `openai-api` | 550 |
| No contract | 0 |
| Total | 950 |

The web app shows this line under the total when some cost is on a plan or has no contract yet. The fee itself is the next section. Cost with no contract shows in the review list's [contract question](/attribute/review#contract). What the plan was worth against its fee is on the [check](/account/bills#reconciliation) of its bill, as covered by the plan.

## Seat plan fees {#seat-fees}

A cost report also shows the fees of seat plans whose bill starts in its range, divided over its rows: by each row's share of the cost of the plan's own messages that month, or as set on the contract: by fixed shares, or by all usage for a chat-only plan (see [Seat plans and clients](/account/bills#seat-fees)). In the worked month, by client:

| Client | Cost | Seat plan fees | No message explains |
| --- | ---: | ---: | ---: |
| Acme | 800 | 200.00 | 0.00 |
| No client | 150 | 0.00 | 20.00 |
| Total | 950 | 200.00 | 20.00 |

The fees stand in a column of their own and are never in the cost. They add up to the fees on the bills, so cost plus seat plan fees is the money a row stands for. Grouped by model, day, label or agent, a fee belongs to no row, and the report shows only its total. The CSV has the column `seat_fees`. A fee invoiced in another currency, such as a Claude Team plan in euros, is converted at the rate of its bill's last day; until that rate is known it is left out.

A cloud bill's [provisioned throughput](/account/bills#provisioned) is a fixed fee too, and goes into the same column, which then reads _Fixed fees_. It is divided the same way, by each row's share of the cost of the messages of the [provisioned models named on the bill](/account/bills#provisioned) in its range, and stays on no client while none is named or in a month with none of their messages. Grouped by contract, it is on the contract's row beside its cost and what no message explains. The messages of the named models ran on the capacity the fee paid for, so _Cost and fees_ counts them once, inside the fee (_In a fixed fee_, [below](#invoice)), and the row comes to the bill. A Bedrock bill of 1,079.75 with 872.41 of provisioned throughput, 30.29 of on-demand messages and 177.05 that no message explains reads:

| Contract | Cost | Fixed fees | No message explains |
| --- | ---: | ---: | ---: |
| aws_bedrock | 30.29 | 872.41 | 177.05 |

## What bills have that no message explains {#unexplained}

A pay-as-you-go bill can hold more than its messages explain: usage sent by no agent, such as the provider's own chat app or a job without telemetry. The report shows that part of each bill whose range starts in it beside the cost, like the seat plan fees: the 20 of the `anthropic-api` bill above. It carries only its contract, so it is on that contract's row when you group by contract, and on the row with no client, project or person otherwise (grouped by person, that row reads _Bills, not on a person_, apart from the [no person](/account/people#no-person) row of messages no one is named on yet); a filter on a client leaves it out. With the seat plan fees, a month whose only data is its bills still shows them: the money paid that no message accounts for. Each bill's own check is under [Bills](/account/bills#reconciliation). The CSV has the column `unexplained_bills`.

## What to invoice {#invoice}

Where a report shows fees, the column _Cost and fees_ is all the money on each row, each message counted once: for a client, what to invoice. A message on a seat plan, such as Claude Team, has a cost at the price table, but the plan's bill charged its fee for it, not that price. So _Cost and fees_ takes the row's cost, leaves out what the plan's fee already pays (the column _On a plan, in its fee_, shown as a minus), and adds the row's seat plan fees and what no message explains. Only a plan bill's extra usage is paid on top of its fee, so that part of the plan usage stays in. A cloud bill's [provisioned throughput](/account/bills#provisioned) works the same way: the messages of the provisioned models named on the bill ran on capacity its fee paid for, so the column, which then reads _In a fixed fee_, takes all of their cost off. A Bedrock bill of 1,060.47, of which 917.94 is provisioned throughput, with 0.91 of on-demand messages and 0.30 on the named provisioned model, reads 1.21 − 0.30 + 917.94 + 141.62 = 1,060.47 by contract.

In the worked month, Acme's 800 holds S1's 400 on Claude Team. Its bill of 250 was the fee of 200 and 50 of extra usage, so 350 of the 400 is in the fee:

| Client | Cost | Seat plan fees | On a plan, in its fee | Cost and fees |
| --- | ---: | ---: | ---: | ---: |
| Acme | 800.00 | 200.00 | −350.00 | 650.00 |
| no client | 150.00 | 0.00 | | 170.00 |

The no client row adds the 20 the API bill has that no message explains. Together the rows come to 820, what the three bills charged (270 + 300 + 250); usage no bill covers yet, such as a month whose bill has not come, adds its cost at the price table.

Rows show a value's title, such as Acme GmbH, with its key under it. The CSV you download from the page has the columns as the page names them: the grouping (such as _Client_), _Title_, _Messages_, _Cost_, the fees, _No message explains_, _On a plan, in its fee_ (with its minus, as on the page) and _Cost and fees_, so the columns add up across a row. The API's CSV names them by field: `key`, `title`, `amount`, `share`, `messages`, `seat_fees`, `unexplained_bills`, `paid_by_fees` and `with_fees` ([API reference](/reference/api/reports)). For an org manager, the Overview shows the same figure per client under _To invoice_, for the month on view, with what stays on no client as _No client (internal)_ and a total that is what the bills charged plus usage no bill covers yet. Until usage reaches a client, it says so and points to [rules](/attribute/rules), such as one that puts a repository's sessions on a client's project. Each line there is rounded to the cent and the total adds up the exact amounts, so the lines can differ from it by a cent; the Overview says so when they do.

Under the total of the fees, each plan has a line that says what its fee was spread over, so you can tell a split by usage from a fixed one:

| Split | The line reads |
| --- | --- |
| By the plan's own messages | `claude-team` 200.00 · spread over 400.00 of its own messages, sent by 1 person |
| By all usage (a chat-only plan) | spread over 950.00 of all usage, as set for a chat-only plan, sent by 2 people |
| Fixed shares | fixed shares by client, whatever the usage |
| Fixed shares by client, in a report by project | fixed shares by client, whatever the usage. A share goes to a project only when its client's default tags name one, else it is on no project: group by client to see the shares. |
| No messages of its own | no messages of its own: unassigned, on no client |
| All usage, in a month with no usage at all | no usage this month: unassigned, on no client |

When the base is under 5 % of the fee, the line adds _Thin base_: a few small runs decide who pays the fee (the line names the grouping, such as which team), and you may prefer all usage or fixed shares ([Seat plans and clients](/account/bills#seat-fees)); on a plan already set to all usage, it suggests fixed shares, such as by headcount. A fixed share kept on no client, such as internal work, is on the row with no client. Fixed shares by one grouping are not divided again by another: in a report by project, a Claude Team fee shared by client stays on _no project_ (the row says so) unless a client's default tags name a project. The base and the number of people are left out in the share view, and when part of that usage is not yours to see.

## Not priced yet {#not-priced}

A message the price table cannot price for certain is not priced yet: a model with no row, or a message with no provider whose model the providers price differently. Its cost is not in the total and is never counted as zero. A report names those models and the messages' token counts by kind on a line of its own, such as "not priced yet: openai/gpt-6 (2 messages, 1.5M input, 50K output)", next to the number of count errors. A token kind with no price row is left out while the rest of the message stays priced. See [Price tables](/reference/pricing-tables#unknown).

## As of {#as-of}

Every report carries its as-of date. As of today it includes every event; as of the [cutoff](/account/cutoff) it is frozen and gives the same answer every time. Hand finance a report as of the cutoff.

## The bill {#bill}

A filtered report never reaches the bill: what the bill has that no message explains carries no tags. The [reconciliation](/account/bills#reconciliation) on each bill's own range is where the two meet.

## Views {#views}

Every report can be shown in another currency at the rate of the range's last day, or as each line's share of the filter's cost instead of money. With [approval](/account/submit#approval) on, a report can show approved messages only.

## Summaries {#summary}

Every session carries the agent's summary and its facts, so a number in a report can always be opened down to what the work was.

## Agent harness reports {#agent-harness}

| Grouping | Example question |
| --- | --- |
| Agent harness | What do we spend in Claude Code against Codex? |
| Agent name | What does the review bot cost across all projects? |
| Model | How much goes to the largest model? |

## Saved reports {#saved}

A saved report is a filter, a grouping and a range, kept for the organization. Everyone sees it with the cost their grants cover; its creator or an org manager reverses it.
