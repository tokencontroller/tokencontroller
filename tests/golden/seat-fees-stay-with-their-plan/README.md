# Seat fees stay with their plan

Two seat plans and two agents that must stay apart (ADR 0037): a Copilot seat plan's fee goes only to the people who used Copilot, never to someone who only used Gemini. Prices per million, input 10 for each model: `gpt-5` at `github`, `gemini-2.5-pro` at `google`, `claude-sonnet-4-5` at `anthropic`.

## The contracts and the month

- `github-seats`, flat, fee 380. Mara's Copilot CLI session S1 on `shop` costs 200. It names provider `github` and no contract, so it gets `github-seats` as GitHub's only contract.
- `claude-team`, flat, fee 150. Tom's Claude Code session S3 on `portal` costs 100 and Mara's S4 on `shop` 300, both sent with the contract.
- `gemini-api`, metered. Tom's Gemini CLI session S2 on `portal` costs 100.

March costs 700: Mara 500, Tom 200. The bills: `b1` 380 for `github-seats` (fee 380, covering S1's 200, all from the fallback), `b2` 150 for `claude-team` (fee 150, covering 400), `b3` 100 for `gemini-api`.

## The fees

Each fee follows only the messages under its own contract:

| Fee | Mara, `shop` | Tom, `portal` |
| --- | ---: | ---: |
| `github-seats` 380, over S1 | 380 | 0 |
| `claude-team` 150, over S3 100 and S4 300 | 112.50 | 37.50 |
| Together, 530 | 492.50 | 37.50 |

Tom used Gemini and Claude Code but never Copilot, so he carries none of the Copilot fee; his Gemini session carries no fee at all, since its contract is metered. By project the figures are the same: `shop` 492.50, `portal` 37.50. By contract: `github-seats` 380, `claude-team` 150.
