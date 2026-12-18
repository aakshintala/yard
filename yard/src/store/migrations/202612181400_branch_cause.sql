-- t-1034: a finding a scoped verify saw on a line the ticket's branch adds
-- or changes, outside the fix round's diff, takes the cause `branch`
-- (review-rounds.md, section 1h). SQLite cannot alter a CHECK, so the table
-- is rebuilt keeping every row, id and column, and its AUTOINCREMENT
-- counter, so no id of a finding ever deleted comes back.
--
-- `misses` refers to `findings`: the check on that reference waits for the
-- commit, by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE findings_aside AS SELECT * FROM findings;
CREATE TEMP TABLE findings_seq AS
    SELECT seq FROM sqlite_sequence WHERE name = 'findings';

DROP TABLE findings;

CREATE TABLE findings (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    review_id INTEGER NOT NULL REFERENCES reviews (id),
    body      TEXT    NOT NULL,
    state     TEXT    NOT NULL,
    cause     TEXT    CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'branch', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed')),
    blocks_main INTEGER NOT NULL DEFAULT 0 CHECK (blocks_main IN (0, 1)),
    follow_up INTEGER REFERENCES tickets (id),
    unasked   INTEGER NOT NULL DEFAULT 0 CHECK (unasked IN (0, 1)),
    severity  TEXT    CHECK (severity IS NULL OR severity IN ('blocks', 'note'))
) STRICT;

INSERT INTO findings (id, review_id, body, state, cause, blocks_main, follow_up, unasked, severity)
SELECT id, review_id, body, state, cause, blocks_main, follow_up, unasked, severity
FROM findings_aside;

UPDATE sqlite_sequence
SET seq = max(seq, (SELECT seq FROM findings_seq))
WHERE name = 'findings' AND EXISTS (SELECT 1 FROM findings_seq);
INSERT INTO sqlite_sequence (name, seq)
SELECT 'findings', seq FROM findings_seq
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'findings');

CREATE INDEX findings_review ON findings (review_id);

DROP TABLE findings_aside;
DROP TABLE findings_seq;
