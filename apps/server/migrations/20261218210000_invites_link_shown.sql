-- When an org manager was shown an invite's link because the service has no
-- mail server to send it (onboarding round 8, self-hosting without mail).
-- They pass the link on themselves, so People counts the person as invited,
-- not as never sent their invite.
ALTER TABLE invites ADD COLUMN link_shown_at timestamptz;
