---
title: "Plans and limits"
description: "Solo, Team plan, Enterprise plan and self-hosted: prices, member and message limits, payment and region."
---

Prices are per organization. Nothing is priced per seat.

## The four plans {#plans}

| Plan | Price | What you get |
| --- | --- | --- |
| Solo | Free forever, hosted | One person, one organization, every feature. No card needed. |
| Team plan | 200 EUR or 200 USD a month per organization, or 2,000 EUR or 2,000 USD a year | Up to 150 members. Grants and roles, approval and reject, the cutoff, Jira sync, hosting in the EU. |
| Enterprise plan | Custom | For more than 150 members, for an isolated instance, or for features the Team plan does not have. An isolated hosted instance in the region you choose, OIDC and SCIM, an audit log, telemetry passthrough to your own collector, cloud bill connectors on request, a support SLA. |
| Self-hosted | Free, AGPL-3.0 | The same product and features as the Team plan with no member limit, from the same open code, on your own Postgres in your own region, with the same built-in price table. The hosted service adds our billing, support and feedback. Community support on GitHub. With a support contract it becomes an Enterprise plan. |

## One account, one organization {#organizations}

One account belongs to one organization. An agency whose clients each have their own AI account runs one organization per client.

## The 150-member limit {#members}

The Team plan stops at 150 members; an organization that needs more moves to the Enterprise plan. Every member counts the same, whatever their role. A person counts from the moment they are invited or imported, whether or not they ever sign in, so in an organization that only sends telemetry everyone you invite counts. Removing someone frees their place; their past messages stay theirs. The Enterprise plan and self-hosted have no member limit.

## Messages per day {#messages}

The hosted service takes in up to 50,000 messages a day for a Solo organization and up to 1,000,000 a day on the Team plan, counted from 00:00 UTC. A message is one model call. One person working with agents all day sends a few thousand, so the limit only stops a runaway script from filling a database other organizations share.

The same day also counts what the usage endpoints receive: up to 500 MB for a Solo organization and 10 GB on the Team plan, as the records arrived. That is about 10 KB for each message of the limit, far more than an agent sends, so it may only matter when an organization keeps content text or sends many records without token counts. Records read again after an upgrade count against neither limit.

A batch that would pass the limit is refused whole with `429 too_many_requests`, and none of its messages count. `tc` keeps the sessions it could not send and sends them with the next `tc submit`. Telemetry exporters try again for a short while and then drop the batch, so those calls are missing from that day's figures; the bill still shows the cost when you [reconcile](/account/bills). A message already on record, such as a call telemetry counted that `tc` later sends with its session, does not count again. Once the day is full, every batch is refused until 00:00 UTC.

The Enterprise plan and self-hosted have no limit.

## Payment and currency {#payment}

An org manager chooses the Team plan under _Billing_ in the app menu, in the _Organization_ group. The _Plan_ section in _Settings_ has a _Choose Team plan_ button to the same page. The org manager pays by card through Stripe. Invoices and the card are under _Billing_ too. The Enterprise plan is paid by invoice. Customers in the EU pay in EUR; everyone else pays in USD.

## Where your data lives {#region}

Solo and the Team plan are hosted in the EU. On the Enterprise plan you choose the region. Self-hosted runs wherever you run it.
