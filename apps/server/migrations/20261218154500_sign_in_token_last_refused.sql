-- When a revoked API token was last sent and refused, so Settings can show
-- a machine that still sends it (at most once a minute).
ALTER TABLE api_tokens ADD COLUMN last_refused_at timestamptz;
