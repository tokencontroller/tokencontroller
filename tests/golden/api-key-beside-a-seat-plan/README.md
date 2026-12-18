# An API key beside a seat plan

Kestrel Digital pays for Claude Team (`claude-team`, flat, fee 200 for December) and, from 10 December, an Anthropic API account (`anthropic-api`, metered). The organization's rule sends Mara's Claude sign-in (`organization.id` `85249816-…`) to `claude-team`. On 2 December three messages arrive, priced at 3 per million input and 15 per million output:

- S1, Mara, Claude Code signed in: 1M input and 0.1M output, 4.50. It reports `anthropic.provider` `firstParty` and her organization.
- L1, Tom, Claude Code with an API key: 2M input, 6.00. Claude Code reports `anthropic.provider` `firstParty` and, with no sign-in, no `organization.id` (ADR 0045).
- X1, Tom, a script that reports only its provider: 1M input, 3.00.

As of 5 December only `claude-team` is on record. S1 has it by rule. X1 says nothing of how it was sent, so it falls back onto the provider's only contract, `claude-team`. L1 was sent with an API key, which a seat plan never pays for, so it has no contract and stands beside the checks.

On 10 December the Console bill `b2` for 1 to 9 December arrives: 6.00 under `anthropic-api`. L1 now falls back onto the provider's only metered contract, `anthropic-api`, and the check balances: 6.00 = 6.00, all of it from the fallback. X1 now cannot choose between two contracts and has none: its 3.00 shows as same provider, no contract.
