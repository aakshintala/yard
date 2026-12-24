-- What the chief was told of a lane host left out for its build
-- (docs/design/worker.md, section 9a): once for each way the order yardd gave
-- it ended, over restarts too. `request` is the order's id, `outcome` the
-- update helper's, or `unanswered`.
CREATE TABLE deploy_hosts_told (
    request TEXT NOT NULL,
    host TEXT NOT NULL,
    outcome TEXT NOT NULL,
    told_at INTEGER NOT NULL,
    PRIMARY KEY (request, host, outcome)
) STRICT, WITHOUT ROWID;
