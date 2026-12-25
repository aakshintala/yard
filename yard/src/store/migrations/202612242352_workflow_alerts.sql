-- Each failed run of a repo's listed workflow that has alerted, by attempt, so
-- it never alerts again, also after a restart (order.md, "A failed listed
-- workflow starts the repo's role"). `created_at` is the run's, so a pass
-- closes only the alerts of runs no later than it.
CREATE TABLE workflow_alerts (
    repo       TEXT    NOT NULL,
    workflow   TEXT    NOT NULL,
    run        INTEGER NOT NULL,
    attempt    INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (repo, workflow, run, attempt)
);
