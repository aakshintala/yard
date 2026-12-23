-- 1 on a keep-list record that only the role that recorded it acts on: it
-- holds at once, for that role alone (docs/design/identities.md section 4a,
-- t-1452). A record written before stays as it was: 0.
ALTER TABLE decisions ADD COLUMN recorder_only INTEGER NOT NULL DEFAULT 0 CHECK (recorder_only IN (0, 1));

-- What a pending `yard answer --owner-said` releases once the owner confirms
-- it, `{"park": <seq>, "events": [[<name>, <payload>], ...]}`: until then its
-- ticket stays on that park. NULL on every other record, and on a pending
-- one written before, whose ticket was released when it was written.
ALTER TABLE decisions ADD COLUMN on_confirm TEXT;
