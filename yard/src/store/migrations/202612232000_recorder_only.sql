-- 1 on a keep-list record that only the role that recorded it acts on: it
-- holds at once, for that role alone (docs/design/identities.md section 4a,
-- t-1452). A record written before stays as it was: 0.
ALTER TABLE decisions ADD COLUMN recorder_only INTEGER NOT NULL DEFAULT 0 CHECK (recorder_only IN (0, 1));
