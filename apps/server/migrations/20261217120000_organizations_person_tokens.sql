-- An organization token for one person: telemetry sent with it is always
-- that person's, whatever ids the agent sends. Its person_id is that
-- member.
ALTER TABLE api_tokens ADD COLUMN pins_person boolean NOT NULL DEFAULT false;
