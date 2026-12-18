# An API key's message falls back onto a metered contract

An agency with a Claude Team plan and an Anthropic API account ran Claude Code with an API key (onboarding round 6). Its messages reported `anthropic.provider: firstParty` and no `organization.id`. Anthropic had two contracts, `claude-team` (flat) and `anthropic-api` (metered), so the fallback chose neither (ADR 0028, ADR 0039). The messages sat under "Same provider, no contract", and the Overview's To invoice came to more than the bills. The only fix was a rule on a signal that no one outside engineering knows. The review list didn't help either: it shows each person's own sessions, so a manager never saw them.

- **An API key is read only from what the agent reports.** A message counts as sent with an API key when the Claude Code mod or tc says `sign_in: api-key`, or when Claude Code reports Anthropic's own route (`anthropic.provider: firstParty`) and names no signed-in organization. Claude Code names the organization on every message of a claude.ai or Console sign-in (`organization.id`, what the shipped sign-in rule reads). A message that reports neither is not one. The provider is still never guessed from the model.
- **The fallback skips flat contracts for such a message.** A seat plan is paid per sign-in and never pays for usage billed to an API key. So the fallback ("the provider's only contract") counts only the provider's contracts that are not flat and not a sign-in's own. Beside one Claude Team plan, `anthropic-api` is then the only one, and the message gets it by the fallback. A hand assignment, the sender's contract, a rule and a project default still come first.
- **The rest takes one click.** Every bill card shows "Same provider, no contract". When it holds money, an org manager can choose _Put these on_ the bill's contract (`POST /bills/{id}/take-no-contract`). This writes one contract assignment on each session holding such a message in the bill's days, the same thing the review list's answer does, so a manager can do it for everyone's sessions. Only a metered bill's card offers it, and a seat plan's bill takes no session with a message sent with an API key.

## Why

The signals already say how the message was paid. A key bills the Console account, and a seat plan never does. Reading that from the agent's own report keeps ADR 0028's rule that nothing is guessed. Narrowing the fallback adds no record, rule or setting, and it runs back over every message like any other contract step. The button closes what is left, such as a script that reports only its provider, without asking a non-engineer to write a rule.

## Consequences

- An organization whose only Anthropic contract is a seat plan now sees its API-key messages under "Same provider, no contract" until it adds the API bill. Before, they fell back onto the seat plan and were counted as covered by its fee.
- A Claude Code message without `organization.id` from a version that did not send it while signed in would be read as an API key. The versions we watch (ADR 0025) all send it.
- No record, field or migration changes. Figures change for logs that held API-key messages beside a seat plan.
