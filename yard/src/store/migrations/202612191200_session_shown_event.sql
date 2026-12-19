-- t-1077: a session's cursor into ticket events (roles.md section 10,
-- Boundaries). Events have their own sequence, apart from `writes`, so the
-- `shown_seq` cursor cannot say which of a ticket's events a session was
-- shown. `shown_event` is the newest event seq when its last prompt was
-- built; NULL for a session whose last prompt was built before it was kept,
-- which a resume shows the whole subject part to.
ALTER TABLE sessions ADD COLUMN shown_event INTEGER;
