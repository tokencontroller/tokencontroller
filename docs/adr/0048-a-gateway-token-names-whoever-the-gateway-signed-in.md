# A gateway token names whoever the gateway signed in

ADR 0046 made the shared organization token unable to name a member who holds a token of their own. That closed the hole of a deleted token file, but it also caught the Claude apps gateway. A cloud customer whose developers sign in to Claude Code through the gateway sends one shared token from the gateway, and the gateway's sign-in puts each person's email in `user.email`. Once that person also gets a token of their own, for Codex or Copilot, every gateway message of theirs lands on _no person_ for good. The strongest identity such a customer has counted for less than a typed `enduser.id` from someone without a token.

An organization token for everyone can now be made as a **gateway token** (`gateway: true` on `POST /api-tokens`, org managers only, never with `person_id`). Only the gateway holds it, in `gateway.yaml`, to relay its signed-in sessions. Telemetry sent with it carries the signal `sent_with: gateway_token`, and its `user.email` and `user.id`, the ids the gateway's sign-in stamps, name a member also when the member holds a token of their own: ADR 0046 does not apply to them. When members or their ids change, a message on _no person_ that came with a gateway token moves by those ids in the same way. Every other id sent with a gateway token, such as `enduser.id`, is a claim under ADR 0046 as before.

Trust comes from the token, never from what a message says about itself. `identity.source: gateway-oidc` is text any sender can write, so the service does not read it. The service drops any `person_by`, `claim_refused` or `sent_with` a sender writes itself. The received record keeps `through_gateway`, and only it says whether a stored message came through a gateway: moving messages from _no person_ and _People_ read it, never the `sent_with` signal, which messages stored before this decision may carry from the sender. Reading stored records again (`tokencontroller reread`) applies the same rule.

With this, a message refused under ADR 0046 also carries `person_by: claim_refused`, so every refused message says so in `person_by` as well as in `claim_refused`.

## Why

It is the smallest change that keeps ADR 0046's proof for the shared token and gives the gateway's sign-in its weight: a flag on a token kind that exists, one condition where the person is found, and no new record kind. Trusting `identity.source` instead would hand the shared token's holders a one-line way around ADR 0046. A separate token prefix or kind would touch every place that takes an organization token, for no difference in what the service checks.

## Consequences

- The gateway token must stay in the gateway. Put in a managed policy's `env` for the direct export, it reaches every machine and anyone could name anyone; the docs say to use the shared token for the direct export, where ADR 0046 still applies.
- The gateway relays what its signed-in clients send without checking it. A developer who writes OTLP by hand to the relay with their own gateway session can still put another address in `user.email`. That takes deliberate work with a session that names them to the gateway, unlike deleting a token file, and the gateway's own logs hold it.
- Messages already on _no person_ from a gateway relayed with the shared token stay there: they carry no `sent_with`, and the service cannot tell them from a deleted token file. Customers switch the gateway to a gateway token, and new messages land on their people.
- _People_ lists the ids a gateway token named apart from the same ids sent another way, as _gateway sign-in_ instead of _unverified_ (`through_gateway` on `GET /telemetry-people`).
