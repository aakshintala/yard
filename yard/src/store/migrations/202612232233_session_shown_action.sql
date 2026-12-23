-- t-1472: a session's cursor into ticket actions (roles.md section 10,
-- Headlines). Actions have their own sequence, apart from `writes` and
-- `events`, so neither cursor can say which of them a session was shown.
-- `shown_action` is the newest action seq when its last prompt was built;
-- NULL for a session whose last prompt was built before it was kept, which
-- goes on from when the activation it last ran was queued.
ALTER TABLE sessions ADD COLUMN shown_action INTEGER;
