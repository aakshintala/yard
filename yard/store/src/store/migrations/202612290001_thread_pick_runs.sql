-- t-2623: what a run of a covered owner thread was started with, and that a
-- message changed the thread's pick under it (docs/design/roles.md section
-- 10, "Owner threads"). `picks` is null for every other run.
ALTER TABLE activations ADD COLUMN picks TEXT;
ALTER TABLE activations ADD COLUMN repick INTEGER NOT NULL DEFAULT 0 CHECK (repick IN (0, 1));
ALTER TABLE sends ADD COLUMN repick INTEGER NOT NULL DEFAULT 0 CHECK (repick IN (0, 1));
