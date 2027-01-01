-- Placement fault replay is incremental: closed ticket history is not
-- scanned by every dispatcher placement. The event log remains the source.
CREATE TABLE placement_fault_cursor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    seq INTEGER NOT NULL
);
INSERT INTO placement_fault_cursor (id, seq) VALUES (1, 0);
CREATE TABLE placement_fault_windows (
    host TEXT NOT NULL,
    fault TEXT NOT NULL,
    ticket INTEGER NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (host, fault, ticket)
);
CREATE TABLE placement_fault_holds (
    host TEXT PRIMARY KEY,
    detail TEXT NOT NULL
);
CREATE INDEX events_placement_faults ON events (seq)
WHERE (name = 'parked' AND json_extract(payload, '$.reason') IN ('environment', 'pass_failed'))
   OR (name = 'job.ended' AND json_extract(payload, '$.outcome') IN ('done', 'approved', 'findings'))
   OR (name = 'unparked' AND COALESCE(json_extract(payload, '$.by'), '') NOT IN ('', 'yardd'));
