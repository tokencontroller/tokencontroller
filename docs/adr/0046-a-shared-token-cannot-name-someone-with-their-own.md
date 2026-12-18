# A shared token cannot name someone who has a token of their own

ADR 0036 made an organization token for one person the proof of whose telemetry it is. The telemetry docs then gave the helper script a fallback: when a person's token file is missing, it sends the shared organization token, so a new hire's usage still arrives. The person's file is in their home folder, so they can delete it. The helper then sends the shared token, and the usage lands on whatever email the agent claims, such as a colleague's. Nothing showed that the colleague, who has a token of their own, was named by a claim.

Telemetry sent with an organization token for everyone no longer names a member who holds a token of their own (an organization token made for them, not revoked). Such a message stays on _no person_, keeps the ids it sent, and carries the signal `claim_refused` with the attribute whose id named the member, such as `user.email`. People shows it under spend on no person as "claimed through the shared token". When members or their ids change, a message on _no person_ never moves to a member who holds a token of their own either.

A member without a token of their own is named by the claim as before, so a new hire with no token file still lands on themselves.

Amended by ADR 0047: telemetry sent with a gateway token, which only a Claude apps gateway holds, is not a shared-token claim for the `user.email` and `user.id` the gateway's sign-in stamps, and names a member with a token of their own by them.

## Why

The smallest change that keeps the proof: one more condition where the person is found, and no new record kind. The alternatives cost more and still leave a hole: refusing the shared token outright loses a new hire's usage; an install recipe for a root-owned per-person file is the right setup but cannot be checked by the service, and the fallback would still impersonate on any machine that missed it.

## Consequences

- Someone who deletes their own token file lands on _no person_, flagged, whoever they claim, also themselves. The org manager sees the flag and the machine.
- A person whose token is made but not on their machine yet lands on _no person_ until it is. Make the per-person tokens when the files go out.
- Revoking a person's token lets the shared token name them again from then on; messages already on _no person_ move at the next change to members.
- The rule is read when the message arrives. Reading stored records again (`tokencontroller reread`) applies the tokens as they are then.
