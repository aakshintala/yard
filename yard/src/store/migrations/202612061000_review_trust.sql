-- Review trust (identities.md ticket 6, migration step 7). One row, written
-- by `yard review trust-on`: from then `yardd` counts only `review.done` and
-- `verify.done` records whose actor is `worker:review`, and refuses to start
-- unless `enforce` is `on` and no job runs as its own child. Never removed.
CREATE TABLE review_trust (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    at INTEGER NOT NULL,
    by TEXT    NOT NULL
) STRICT;

CREATE TRIGGER review_trust_no_update BEFORE UPDATE ON review_trust
BEGIN
    SELECT RAISE(ABORT, 'review trust is never changed');
END;

CREATE TRIGGER review_trust_no_delete BEFORE DELETE ON review_trust
BEGIN
    SELECT RAISE(ABORT, 'review trust is never turned off');
END;
