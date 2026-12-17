# A sign-in's contract is never the fallback

The rule we ship on Claude sign-ins (ADR 0028) gives a Claude Code message signed in to a Claude organization that sign-in's own contract, `anthropic-` and the first eight characters of the organization's id, and creates it. One such run in an organization that had no other Anthropic contract made it the provider's only contract, and from then on every message sent with an API key fell back onto it. A manager could neither rename it nor say it was the Claude Team plan typed in under Bills, and the rule that made it was listed nowhere.

- **The fallback skips a sign-in's own contract.** A contract the shipped rule gives and no bill is for is the sign-in's own. The fallback ("the provider's only contract") counts only the others, so an API key's message gets a contract only from a contract that is not someone's login, or stays without one and shows beside the check. A bill that names the contract makes it a contract like any other. A name given to it does not.
- **Saying which contract a sign-in is, is a rule.** An org manager sends a sign-in's contract to another contract of the same provider (`POST /contracts/{key}/send`). This writes an ordinary organization rule on `organization.id` (case-insensitive prefix of the eight characters) that gives the other contract. It wins over the shipped rule, runs back over every message as contract rules do, and is removed like any rule. The sign-in's contract then has no message and is gone from the list.
- **The shipped rule is listed.** The Rules screen shows it under Shipped rules with the contracts it brought; the API keeps listing only recorded rules.

## Why

An API key names no organization, so nothing ties its messages to a login's contract. Falling back onto it put pay-as-you-go usage on a contract that, for a Claude Team login, is really a seat plan. Using a rule for "this login is that contract" needs no new record: it is what a manager could already type by hand, made one click, and it can be undone.

## Consequences

- An organization whose only Anthropic contract is a sign-in's sees its API-key messages under "same provider, no contract" until it adds a bill or a contract for them.
- No record, field or migration changes. Figures change for logs where the fallback had given a sign-in's contract.
