# A shared token cannot name someone who has a token of their own

ADR 0036 made an organization token for one person the proof of whose telemetry it is. The telemetry docs then gave the helper script a fallback: when a person's token file is missing, it sends the shared organization token, so a new hire's usage still arrives. The person's file is in their home folder, so they can delete it. The helper then sends the shared token, and the usage lands on whatever email the agent claims, such as a colleague's. Nothing showed that the colleague, who has a token of their own, was named by a claim.

Telemetry sent with an organization token for everyone no longer names a member who holds a token of their own (an organization token made for them, not revoked). Such a message stays on _no person_, keeps the ids it sent, and carries the signal `claim_refused` with the attribute whose id named the member, such as `user.email`. People shows it under spend on no person as "claimed through the shared token". When members or their ids change, a message on _no person_ never moves to a member who holds a token of their own either.

A member without a token of their own is named by the claim as before, so a new hire with no token file still lands on themselves.

The rule stops the shared token from naming a token holder by itself. It does not stop an org manager: _This is…_ on a row of _no person_ (`POST /telemetry-people/this-is`) is an explicit choice, and moves every message on _no person_ that carries that id to the member chosen, also when they hold a token of their own, also when the messages named them through the shared token, such as usage sent before their own token reached them. The move is a new message event recorded by the org manager, as every move from _no person_ is. It moves the messages there at that moment and changes no rule: later shared-token messages with the same id stay on _no person_ until an org manager says so again.

Which messages stay on _no person_ because they name a token holder is read the same way wherever it is counted: by the rule that moves messages (`ClaimRules`) as members, their ids and tokens stand now, not by the `claim_refused` signal a message got when it arrived. People, the Overview and the import preview count the same messages. An id an org manager saved on a token holder under _Other ids_ therefore marks its waiting messages as naming them, like a claim, and the row offers _This is…_ for them.

Amended by ADR 0048: telemetry sent with a gateway token, which only a Claude apps gateway holds, is not a shared-token claim for the `user.email` and `user.id` the gateway's sign-in stamps, and names a member with a token of their own by them.

## Why

The smallest change that keeps the proof: one more condition where the person is found, and no new record kind. The alternatives cost more and still leave a hole: refusing the shared token outright loses a new hire's usage; an install recipe for a root-owned per-person file is the right setup but cannot be checked by the service, and the fallback would still impersonate on any machine that missed it.

## Consequences

- Someone who deletes their own token file lands on _no person_, flagged, whoever they claim, also themselves. The org manager sees the flag and the machine.
- A person whose token is made but not on their machine yet lands on _no person_ until it is. Make the per-person tokens when the files go out.
- Revoking a person's token lets the shared token name them again from then on; messages already on _no person_ that name them move at once.
- An org manager who moves a refused claim onto its member vouches for it; the log names who moved it.
- The rule is read when the message arrives. Reading stored records again (`tokencontroller reread`) applies the tokens as they are then.
