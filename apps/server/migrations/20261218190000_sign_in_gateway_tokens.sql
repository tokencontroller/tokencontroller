-- An organization token that only a Claude apps gateway holds: the user.email
-- and user.id the gateway's signed-in sessions stamp name the member, also one
-- with a token of their own (ADR 0048).
ALTER TABLE api_tokens ADD COLUMN gateway boolean NOT NULL DEFAULT false;

-- Received with a gateway token: reading the record again trusts its claims
-- the same way.
ALTER TABLE received_records ADD COLUMN through_gateway boolean NOT NULL DEFAULT false;
