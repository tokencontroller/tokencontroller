# Seat fees split over clients

An agency's seat plans, and their fees spread over its clients (ADR 0033). Prices per million: Claude Sonnet 4.5 at `anthropic`, input 10. Project `shop` brings client `acme`; project `portal` brings client `globex`.

## The contracts and the month

- `anthropic-api`, metered. Mara's session S1 on `shop` costs 300 and Tom's S3 on no project 100.
- `claude-team`, flat, fee 150 a month. Tom's S2 on `portal` costs 100, on the plan.
- `chatgpt-business`, flat, fee 120 a month: chat seats, so no message ever has this contract. On 3 April someone sets fixed shares on it: client `acme` 25 %, `globex` 75 %.

March costs 500 at the price table: `acme` 300, `globex` 100, no client 100. The bills: `b1` 400 for `anthropic-api`, `b2` 150 for `claude-team` (fee 150), `b3` 120 for `chatgpt-business` (fee 120), and in May `b4` for `claude-team` in April, with no fee on it, so the contract's 150 counts because the bill is for one whole month.

## The fees by client

Without fixed shares a fee follows the usage under its own contract in its bill's range (ADR 0040). `claude-team`'s only March message is Tom's S2 on `portal`, so all of its 150 goes to `globex`. `chatgpt-business` has no messages of its own, so its fee follows all of March's usage, whatever the usage's contract: `acme` 300 of 500, `globex` 100, no client 100.

| As of | Fee | `acme` | `globex` | No client |
| --- | --- | --- | --- | --- |
| 2 April | `claude-team` 150 by its own usage | 0 | 150 | 0 |
| 2 April | `chatgpt-business` 120 by all usage | 72 | 24 | 24 |
| 2 April | Together, 270 | 72 | 174 | 24 |
| 5 April | `claude-team` 150 by its own usage | 0 | 150 | 0 |
| 5 April | `chatgpt-business` 120 by fixed shares | 30 | 90 | 0 |
| 5 April | Together, 270 | 30 | 240 | 0 |

The same parts answer every other grouping. By person: Tom 150 of `claude-team`, and 120 of `chatgpt-business` on no person, because its fixed shares are on clients. By project: `portal` 150, none 120. By contract: `claude-team` 150, `chatgpt-business` 120. The fees always add up to the fees on the bills, 270; the cost of 500 stays as it was.

April has no usage, so `b4`'s fee of 150 stays in one part with only its contract: on no client.
