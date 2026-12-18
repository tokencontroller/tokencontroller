# A seat plan's fee stays with its own messages, and Copilot calls are GitHub's

ADR 0033 spread a flat contract's fee over all the usage in its bill's range, whatever the usage's contract. A platform team with Copilot Business seats, Gemini on an API key and Codex then saw the Copilot fee on people who only used Gemini, on teams with no Copilot use and on no person. For "spend per team", which is the figure such a team shows its finance people, that is wrong. At the same time the Copilot seat bill covered nothing, because Copilot CLI's spans did not always lead its messages to the GitHub contract.

## Decision

Jan, who owns the product, handed this decision on 2026-12-17: "decide the seat plan fee too". The project's coordinator decided it with an advisor:

- **A fee follows its own contract's messages.** Each bill of a flat contract is spread over the tag sets of the lines with that contract in the bill's range, in proportion to their cost at the price table. Lines under other contracts carry none of it.
- **No usage of its own: unassigned overhead.** When the contract has no priced line in the range, the fee stays in one part with only its contract: on no client, no person and no team. There is no fallback to all usage; the line also shows that the seats sat idle.
- **Chat-only plans** such as ChatGPT Business have no messages, so their fee is unassigned overhead too until the contract says otherwise. The contract may say so in one of two ways: fixed shares (ADR 0033), or `fee_follows_all_usage`, which spreads the fee over all priced usage in the bill's range, of any contract. Fixed shares win when both could apply; the API refuses both at once. Following all usage is a choice made for the plan, never a fallback.
- **Reports show each fee's base.** A cost report lists each plan in its seat fees with how it was split (`usage`, `all_usage`, `fixed` or `unsplit`), the cost it was spread over and the number of people who sent that usage, and names the tag a fixed split is on. The base is left out where part of the usage is hidden from the caller, and in the share view.
- **A fee on a thin base is flagged, not changed.** When the usage a fee is spread over (its own messages, or all usage) cost something but less than 5 % of the fee, each unit of usage carries more than twenty of fee, and a few small runs decide where a whole seat plan goes. A simulated agency found its 360 Claude Team fee, twelve seats mostly used for chat, following 0.0032 of one person's Claude Code use. The core's `thin_base` decides it (`THIN_BASE_PERCENT` = 5); the report's line for the plan (`thin_base`), the bill's check (`fee_base`, `thin_base`), Contracts and the Change dialog warn and point to all usage or fixed shares. The default stays: the warning never moves the fee. The service knows no seat count, so the rule compares money, not seats; 5 % lets an agent team's own plan pass, whose usage at the price table is usually near or above its fee, and catches a chat plan carried by a few runs.
- **Fixed shares may keep a part on no value.** `fee_shares.unassigned` is a percent of the fee kept on no value of the shares' name, such as internal work on no client. It counts toward the 100, and its part carries only the contract, so reports show it on the row without a value, like an unsplit fee. The Change dialog offers it as "No client (internal)".
- **Copilot CLI's calls are GitHub's.** A Copilot CLI chat span gets provider `github` unless its `server.address` names a server other than GitHub's Copilot API (`*.githubcopilot.com`, or a `*.ghe.com` tenant): only a call made with a model key of one's own (Copilot's `COPILOT_PROVIDER_*` settings) is billed by the provider in `gen_ai.provider.name`. The name stays a signal either way. With one GitHub contract, the fallback then puts the messages under it, so the seat bill's check shows what the seats covered.

## Why

A seat plan's fee pays for the seats, and the people who used those seats are the ones whose work ran under the contract. Spreading by the plan's own messages keeps one model (the parts still add up to the fee and still answer every grouping) and needs no setting. Spreading an idle or unmeasured plan over everyone else's work would hide both the idle seats and a plan whose messages never reached it; one honest overhead line shows them. Taking the provider from where the call went, rather than from the model's maker, follows ADR 0028: the provider is who bills the call, and is never guessed from the model's name.

## Consequences

- Reports by client, person or team move each plan's fee onto the people who used that plan. In the docs' worked month, the Claude Team plan's 200 goes to Acme alone, since its only session, S1, is Acme's.
- A client's share of a seat fee moves month to month with the other clients' usage under the same plan.
- A plan used both for chat and by an agent, such as Claude Team, is measured only by the agent's messages; the docs suggest fixed shares for it.
- Copilot messages taken in before this change keep the provider they were stored with.
- An agency that bills seat fees on can keep its own share internal with fixed shares, and sees a warning before a thin base puts a whole plan on one client. Golden case `seat-fee-internal-share` holds the share on no client.
- The golden case `seat-fees-stay-with-their-plan` holds two seat plans and two agents that stay apart; `seat-fee-split` changed with this ADR (its chat plan is unassigned until its fixed shares are set).
