# Telemetry names a person by a token or by a claim, and no-person messages move when an id arrives

Telemetry sent with the organization token names its person by what the agent sends: `user.email`, `enduser.id` and the other ids, matched against members' emails and other ids. Anyone holding the token can send any id, so anyone can put spend on a colleague; and a message that named nobody stayed on _no person_ for good, even after the missing id was added. Three changes close both, without a new record kind.

- **An organization token can be made for one person.** `POST /api-tokens` with `kind: organization` takes a `person_id`; the token's person is that member and `pins_person` is set. Every message and activity sent with it is that member's, whatever ids the agent sends. The received record keeps `person_pinned`, so reading it again gives the same person. A token for everyone works as before.
- **Every telemetry message says how its person was found.** The signal `person_by` is `token`, or the attribute whose id named the member (such as `user.email`). The ids the agent sent stay on every message as signals, not only on _no person_. A screen shows which ids named which member, from which machines: a claim, unchecked.
- **A no-person message moves to the member an id now names.** When a member is invited, imported or given other ids, every message in force on _no person_ whose ids now name a member gets a new message event: the same message with that person and `person_by`, superseding the old event and recorded by whoever made the change. Messages dated before the cutoff move only when that person holds adjust. `user.name`, which Copilot CLI sends as the GitHub login when its identity capture is on, is looked up last.

## Why

The person of a message is part of the message record (ADR 0022), fixed when it arrives. A superseding event already corrects a record in place: the fold takes the latest, the log keeps both, and figures as of an earlier moment do not change. A mapping from id to person in the fold would make every reader of `message.person` follow it, for one use. A token for one person is the cheapest proof the service can check: device management tools already template one value per machine, and the token is that value.

## Consequences

- A move writes one event per message. A rollout of weeks on _no person_ is thousands of events once, which the log handles like the telemetry that made them.
- Reports as of today change when a message moves; reports as of a moment before the move do not.
- Activities on _no person_ do not move; no figure reads them.
- A token for one person on a shared machine puts everyone's use on that person. That is the admin's choice when making it.
- A token for one person stops taking telemetry (401) once that person leaves the organization.
