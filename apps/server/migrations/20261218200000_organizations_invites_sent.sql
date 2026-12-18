-- When an invite was last mailed, and how its mail told the person to send
-- usage: `telemetry` (the organization's managed settings, nothing to
-- install) or `install` (tc and the Claude Code mod). An invite never
-- mailed, such as one from an import without invites, has no `sent_at`, so
-- People can offer to send it.
ALTER TABLE invites ADD COLUMN sent_at timestamptz;
ALTER TABLE invites ADD COLUMN setup text CHECK (setup IN ('telemetry', 'install'));
