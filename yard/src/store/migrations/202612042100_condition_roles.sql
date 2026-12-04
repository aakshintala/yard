-- Wait conditions reach the role that can act (docs/design/parks.md,
-- section 1; D-148-1). `role` is the addressee of the condition's alert and
-- clearing note; a row from before this has none, and its key is read by
-- the old names: `ci:<repo>` there is the GitHub outage, `github:<repo>`.
-- `detail` is what the alert names: a red main's failed checks, the runs a
-- CI wait is stuck on.
ALTER TABLE conditions ADD COLUMN role TEXT;
ALTER TABLE conditions ADD COLUMN detail TEXT;
