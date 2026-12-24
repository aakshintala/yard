-- What a timed reminder waits for that no event tells, as `yard commitment
-- add --no-event` gave it (roles.md, section 2a).
ALTER TABLE commitments ADD COLUMN no_event TEXT;
