-- The event record an alert names survives card wording and restarts.
CREATE TABLE alert_records (
    post INTEGER NOT NULL REFERENCES posts(id),
    kind TEXT NOT NULL CHECK (kind IN ('park', 'job', 'finding')),
    record INTEGER NOT NULL,
    PRIMARY KEY (post, kind, record)
);

-- A role's note acknowledges only the events preceding its write, even
-- when a later churn event is written in the same millisecond.
CREATE TABLE ticket_note_sequences (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    after_seq INTEGER NOT NULL
);
