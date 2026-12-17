# A session is submitted once the service has it, and a late one submits its window again

Builds on ADR 0010, ADR 0017 and ADR 0022. A submit covers a person's messages inside a window of whole days. Before this decision `tc` called a session submitted as soon as a submitted window covered its day, whether or not the service had ever received it, and the service answered a second submit on the same day with `409`. A session started after the day's first submit was never sent, never shown in `tc review`, and exported as `submitted`. A tag before the first submit asked the service to split a session it did not know (`404`); a tag after it was refused until a manager rejected the submission.

- **`tc` keeps what the service accepted.** For each session it notes how many messages it had and its split by hand when the service took its token entry. A session is submitted on the machine only when the service has it as it is now and a submission covers it. A session that arrived or changed since is open, whatever day it falls on. The token entry's `local_id` carries the message count, so a session that grew is read again and one sent again unchanged adds nothing.
- **A submit takes in what arrived or changed inside a submitted window.** When the day is already submitted and messages of the person arrived there, or a split on one of their sessions there was written, after that submission, the service submits that window again. The core already replaces a submission of the same window, so its approval starts over. With nothing new it is still `409`, which `tc` reads as "already submitted".
- **A tag goes where the session is.** Before the service has the session, `tc tag` keeps the split on the machine and it goes with the session's token entry. Once the service has it, the split goes to the service at once, also after submitting; the session is open again until the next submit.
- **`GET /me/context` is read by a reader of its own** that mirrors the service's schema, and a test runs the docs' quick start with the real `tc` binary against the real service, so the two cannot drift again. The context also carries the person's submissions, the open request to submit, and the contracts the rules set (key, provider and kind only), so the machine prices messages as the service does.

## Why

Whole-day windows are how people and managers think about submitting, and the core's fold already handles a window submitted again, so no new record or query was needed. The alternative, windows down to the minute, would have changed the core's submit record and every report that reads it. Re-submitting the window keeps approval honest: a manager never approves figures that changed after they looked. Counting a session as submitted only once the service has it is the one rule that makes "nothing marked submitted unless the service accepted it" true on every path, including a failed call halfway through.

## Consequences

- A person who installs this `tc` over an older one sees the sessions the older one called submitted as open once, and the next `tc submit` sends them again. The service counts each message once; it submits a window again only where something it did not have arrives, and that approval starts over.
- A manager who approved a window sees it as submitted again after a late session or a later split in it.
