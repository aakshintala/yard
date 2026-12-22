-- One persistent timeout record per ticket; counters survive jobs and heads.
CREATE TABLE slot_waits (
    ticket INTEGER PRIMARY KEY REFERENCES tickets(id),
    job TEXT NOT NULL,
    cause TEXT NOT NULL,
    count INTEGER NOT NULL DEFAULT 0,
    since_ms INTEGER
);
