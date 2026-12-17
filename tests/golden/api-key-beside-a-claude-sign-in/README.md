# An API key beside a Claude sign-in

Kestrel Digital's Mara runs Claude Code signed in to a Claude organization; her messages carry `organization.id` `85249816-…`. Tom calls the Messages API with an API key, which names no organization. On 2 December each sends one message: Mara's costs 3.00 + 1.50 = 4.50 (1M input at 3, 0.1M output at 15), Tom's 2M input at 3 = 6.00.

The rule we ship on sign-ins gives Mara's message the contract `anthropic-85249816` (by rule). It is that sign-in's own contract: the fallback never gives it. So on 5 December Tom's message has no contract, although `anthropic-85249816` is the only anthropic contract; before this case it went there by the fallback.

On 10 December the Console bill `b1` for 1 to 9 December arrives, 6.00 under `anthropic-api`. Now anthropic has one contract the fallback may give, and Tom's message falls back onto it: the check is 6.00 = 6.00, with 0.00 unexplained and all 6.00 from the fallback. Mara's message stays on the sign-in's contract.
