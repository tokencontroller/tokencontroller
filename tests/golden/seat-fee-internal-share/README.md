# A seat fee's fixed share kept on no client

An agency keeps part of its Claude Team fee internal: fixed shares need not all go to clients (ADR 0040). Prices per million: Claude Sonnet 4.5 at `anthropic`, input 10. Project `shop` brings client `acme`; project `portal` brings client `globex`.

## The contract and the month

- `anthropic-api`, metered. Mara's session S1 on `shop` costs 300 and Tom's S3 on no project 100.
- `claude-team`, flat, fee 150 a month. Tom's S2 on `portal` costs 100, on the plan.
- On 3 April someone sets fixed shares on `claude-team`: client `acme` 60 %, and 40 % on no client, written `client acme=60;(none)=40` in `contracts.csv`. The share on no value is the agency's own work.

March costs 500 at the price table. The bills: `b1` 400 for `anthropic-api`, `b2` 150 for `claude-team` (fee 150).

## The fee by client

| As of | How | `acme` | `globex` | No client |
| --- | --- | --- | --- | --- |
| 2 April | By its own messages: Tom's S2 on `portal` | 0 | 150 | 0 |
| 5 April | Fixed shares, 60 and 40 on no client | 90 | 0 | 60 |

The 60 is one part with only its contract, `fixed; contract=claude-team`, so every report puts it on the row without a value: no client, no person, no project. By person, all 150 is on no person, since the shares are on clients. The parts still add up to the fee, 150; the cost of 500 stays as it was.
