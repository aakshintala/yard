-- t-1013: the last `yard/ci` verdict yardd posted on an open PR no ticket
-- owns (ci-throughput.md section 1, "Which PRs get `yard/ci`"). A ticket's
-- verdict is on its own record as `verdict.posted`; one of these has no
-- ticket, so it is kept here, one row per PR, its newest head's. `payload` is
-- the same JSON `verdict.posted` records. A row goes once its PR is no
-- longer open.
CREATE TABLE hand_verdicts (
    repo      TEXT    NOT NULL,
    pr        INTEGER NOT NULL,
    head      TEXT    NOT NULL,
    payload   TEXT    NOT NULL,
    posted_at INTEGER NOT NULL,
    PRIMARY KEY (repo, pr)
) STRICT;
