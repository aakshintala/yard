-- console-api.md, Alerts a role acts on (t-793): `away` is the address a host alert's wait must
-- not come from, kept so the judgement after `yardd` starts applies it again.
-- A wait a restart found open is closed, `lost`: it ended then, but its
-- connection is gone and gets no grace.
ALTER TABLE role_alerts ADD COLUMN away TEXT;
ALTER TABLE waiters ADD COLUMN lost INTEGER NOT NULL DEFAULT 0;
