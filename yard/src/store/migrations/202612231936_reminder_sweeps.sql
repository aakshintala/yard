-- t-1476: timed reminders (`at:`, `in:`, `every:`) wait for the role's next
-- ten-minute sweep and go to one run together (docs/design/roles.md section 2a).
-- `waiting_since` is when a fire or a return began waiting for a sweep, NULL
-- when none waits: a row fired before this keeps NULL and is not run again.
-- A batch member keeps the wait it came with, for a return without a run.
-- `clean_runs` counts the clean runs that left an `at:` or `in:` one open.
ALTER TABLE commitments ADD COLUMN on_time INTEGER NOT NULL DEFAULT 0 CHECK (on_time IN (0, 1));
ALTER TABLE commitments ADD COLUMN waiting_since INTEGER;
ALTER TABLE commitments ADD COLUMN clean_runs INTEGER NOT NULL DEFAULT 0 CHECK (clean_runs >= 0);

CREATE TABLE reminder_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 600000 = 0),
    ended_at INTEGER,
    UNIQUE (role, sweep_at)
) STRICT;
CREATE TABLE reminder_batch_members (
    batch INTEGER NOT NULL REFERENCES reminder_batches(id),
    commitment INTEGER NOT NULL REFERENCES commitments(id),
    waiting_since INTEGER NOT NULL,
    PRIMARY KEY (batch, commitment)
) STRICT;
CREATE INDEX reminder_batch_members_commitment ON reminder_batch_members (commitment);
