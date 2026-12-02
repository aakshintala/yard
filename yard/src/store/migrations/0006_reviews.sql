-- A review of one commit and the findings it raised. A review with no
-- findings approves; every finding blocks until it is closed.
CREATE TABLE reviews (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    kind      TEXT    NOT NULL,
    commit_id TEXT    NOT NULL,
    job_id    INTEGER NOT NULL REFERENCES jobs (id),
    at        INTEGER NOT NULL
) STRICT;

CREATE INDEX reviews_ticket ON reviews (ticket_id);

CREATE TABLE findings (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    review_id INTEGER NOT NULL REFERENCES reviews (id),
    body      TEXT    NOT NULL,
    state     TEXT    NOT NULL
) STRICT;

CREATE INDEX findings_review ON findings (review_id);
