-- The member a sign-in link was shown for, when an invite on a service with
-- no mail server shows one (onboarding round 9). The link signs in only that
-- member of that organization, and it is deleted when they are removed, sign
-- in, or are shown a new one.
ALTER TABLE sign_in_links
    ADD COLUMN invite_person_id uuid REFERENCES people (id) ON DELETE CASCADE;
CREATE INDEX sign_in_links_invite_person ON sign_in_links (invite_person_id)
    WHERE invite_person_id IS NOT NULL;
