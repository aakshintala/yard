-- t-1149: lanes a role held on a host for one repo with `yard caps --host <h>
-- --reserve <repo>=<n>` (repos.md section 5, "Lanes held for a repo"). A row
-- overrides `[hosts.<h>] reserve` for that repo; 0 holds none.
CREATE TABLE lane_reserves (
    host  TEXT    NOT NULL,
    repo  TEXT    NOT NULL,
    lanes INTEGER NOT NULL CHECK (lanes >= 0),
    PRIMARY KEY (host, repo)
) STRICT, WITHOUT ROWID;
