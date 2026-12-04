-- What a ticket moved from another tool's tracker carries (move.md section 2).
-- `labels` is a JSON array of strings, sorted, with no repeat. `branch` is
-- the remote branch the ticket's work is on when it is not yard's own
-- `yard/t-<n>`. `rounds_before` counts fix rounds used before yard.
-- `diagnose_first` gives a ticket of any kind the diagnose step.
ALTER TABLE tickets ADD COLUMN labels TEXT NOT NULL DEFAULT '[]';
ALTER TABLE tickets ADD COLUMN milestone TEXT;
ALTER TABLE tickets ADD COLUMN branch TEXT;
ALTER TABLE tickets ADD COLUMN rounds_before INTEGER NOT NULL DEFAULT 0
    CHECK (rounds_before >= 0);
ALTER TABLE tickets ADD COLUMN diagnose_first INTEGER NOT NULL DEFAULT 0;

-- A ticket's holds: conditions that end by themselves, before which the
-- ticket is not ready. At most one `date` and one `sighting` hold a ticket;
-- any number of `issue` holds, one per issue. `issue` is 0 unless the kind
-- is `issue`; `until` (milliseconds) is set only for a `date` hold, which
-- has ended once the clock reaches it.
CREATE TABLE holds (
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    kind      TEXT    NOT NULL CHECK (kind IN ('date', 'sighting', 'issue')),
    issue     INTEGER NOT NULL DEFAULT 0,
    until     INTEGER,
    set_at    INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, kind, issue),
    CHECK ((kind = 'date') = (until IS NOT NULL)),
    CHECK ((kind = 'issue') = (issue > 0))
) STRICT, WITHOUT ROWID;
