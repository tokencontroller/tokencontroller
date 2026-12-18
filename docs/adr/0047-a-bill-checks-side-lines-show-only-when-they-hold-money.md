# A bill check's side lines show only when they hold money

An agency's operations lead read every bill card in onboarding round 7. Each card showed "Same provider, no contract 0.00" and "Contract only from the provider 0.00", and the Anthropic API card carried a grey _gap_ badge for its 273 of API use that no agent reports. None of it asked her to do anything, and _gap_ read like an error. In a report by project, the Claude Team fee, shared by client with fixed shares, sat whole on _no project_ and looked like a fee nobody placed.

- **The two lines beside a check show when they hold money.** ADR 0045 put "Same provider, no contract" on every card, 0.00 included, so a check could never balance by leaving messages out. A line at 0.00 leaves nothing out, so it now says nothing. A line that holds money shows as before, with _Put these on_ under the first on a pay-as-you-go bill.
- **Part of a bill no message explains carries no badge by itself.** On an API account it is normal: the provider's chat app, a script that sends no usage. The check names it in its figures. Only when messages of the same provider have no contract yet, so that some of that part may be theirs, does the check say _messages with no contract_.
- **Fixed shares are not divided again by another grouping.** Shares by client go to clients. In a report by project, a share reaches a project only through the client's default tags, and the rest stays on the row with no project. This is how the fold already worked; the report now says it on the plan's line and on that row ("with fees in fixed shares by client"), and points to the report by client. Splitting the shares by usage in another grouping was not chosen: a fixed share is a choice someone made by client, and spreading it by project would invent a second split nobody set.

## Consequences

- No event, record, field or figure changes. Only what the web app shows.
- The docs (Bills, Checking a number, Reading reports) say that the side lines are left out at 0.00 and that the _gap_ word is gone.
