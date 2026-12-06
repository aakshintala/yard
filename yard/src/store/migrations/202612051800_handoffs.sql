-- Handoffs (`docs/design/pipeline.md`, section 3; ticket P2). The form a job
-- submits with `yard job end`, validated against its node's form: one row per
-- job at most. `form` is the form as JSON, each text field leak-scanned.
CREATE TABLE handoffs (
    id      INTEGER PRIMARY KEY,
    job     INTEGER NOT NULL UNIQUE REFERENCES jobs (id),
    ticket  INTEGER NOT NULL REFERENCES tickets (id),
    node    TEXT    NOT NULL,
    outcome TEXT    NOT NULL,
    form    TEXT    NOT NULL,
    at      INTEGER NOT NULL
) STRICT;
CREATE INDEX handoffs_ticket ON handoffs (ticket);
