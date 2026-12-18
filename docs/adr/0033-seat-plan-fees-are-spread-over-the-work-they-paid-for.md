# Seat plan fees are spread over the work they paid for

Partly superseded by ADR 0040: a fee follows only the messages under its own contract, and a plan with none of its own in the range (idle or chat-only seats without fixed shares) stays on one unassigned overhead line instead of following all usage.

A small agency's AI bill is mostly seat plans and chat: Claude Team, ChatGPT Business, Copilot or Cursor seats. Until now a flat contract's fee stood on its own check and reports showed cost at the price table only, so a report by client left most of the money out. Jan, who owns the product, chose this from the options put to him: a seat plan's fee is split by each client's share of usage, and a contract may set fixed shares by hand.

- **A flat bill's fee is spread over the usage in its range.** For each bill of a flat contract whose fee is known (the bill's own, else the contract's when the bill is one whole month, as in the check), the fee is divided over the tag sets `T*(s)` of every line in the bill's range, whatever their contract, in proportion to their cost at the price table. Each part carries its line's tags with `contract` set to the flat contract. One set of parts answers every grouping: by client, project, person or team the parts add up the same way the cost does (formula 4). Messages under the plan itself count like any other: the seat paid for the person's work, not for one contract.
- **Fixed shares win when set.** A flat contract may hold `fee_shares`: one tag or attribute name and a percent per value, adding up to 100. The fee is then divided by those percents, each part carrying the value closed under its defaults and the contract. The service refuses shares that do not add up to 100, name a value not on record, or sit on a metered contract. Changing them is a new tag value record of the contract, so reports as of an earlier date keep the earlier shares.
- **Nothing is created or lost.** The parts of a fee add up to the fee exactly (`Money::allocate`). A range with no priced usage leaves the fee in one part with only its contract: in a report by client it is the line with no client. A fee in another currency than the prices is not spread.
- **Beside the cost, never in it.** `C(F, w)` stays the cost at the price table (ADR 0024); the fee parts are a second figure computed by the same fold, `State::fee_shares` and `State::fees_by_tag`. A report counts a part when its range holds the first day of the bill's range, so a monthly report gets each month's fee once. The cost report adds `seat_fees` to its total and to each row where the grouping is a tag, attribute or person; groupings such as model or day show the total only. Fee parts follow view grants by their tags, like lines.

## Why

The fee is real money that a client report must show, and the agents' cost is the only measure of each client's work that the log already holds. Spreading over whole tag sets, rather than over the values of one chosen name, keeps one model: there is no setting that says which name a fee follows, and no report can disagree with another. Chat seats such as ChatGPT Business have no messages of their own (Scope: chat never becomes a message), so their fee can only follow the agents' work or a share set by hand. Keeping the fee out of `C(F, w)` leaves every check, plan and deviation as it was.

## Consequences

- No new record kind and no migration: the shares are a field of the contract's terms, and old terms read as "by usage".
- A month in which one client's agents ran most of the work carries most of the seat fees too. An agency that bills seats by headcount sets fixed shares instead.
- The golden case `seat-fee-split` holds a seat plan spread by usage, a chat seat plan with fixed shares set later, and a month with no usage.
