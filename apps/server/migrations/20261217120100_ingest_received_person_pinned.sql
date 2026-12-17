-- A received record sent with an organization token for one person: read
-- again, its records are still received_by's.
ALTER TABLE received_records ADD COLUMN person_pinned boolean NOT NULL DEFAULT false;
