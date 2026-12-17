-- A member's other ids: emails and account ids their agents may report
-- instead of the address they sign in with, such as a claude.ai login or
-- the enduser.id an administrator sets for a cloud route. Telemetry finds
-- the person of a message by the member's email or any of these. Stored
-- lowercased; one id names one member of an organization.
CREATE TABLE person_other_ids (
    organization_id uuid NOT NULL,
    person_id uuid NOT NULL,
    other_id text NOT NULL
        CHECK (other_id = lower(trim(other_id)) AND other_id <> '' AND char_length(other_id) <= 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, other_id),
    FOREIGN KEY (organization_id, person_id) REFERENCES people (organization_id, id) ON DELETE CASCADE
);

CREATE INDEX person_other_ids_person ON person_other_ids (person_id);
