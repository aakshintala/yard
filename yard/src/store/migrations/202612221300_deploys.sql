-- One row per deploy of yard itself (docs/design/worker.md, section 9a).
-- `request` counts the requests yardd has asked its host's updater for; 0 is
-- none yet. `caps` is the JSON of each host's caps before the drain.
-- `confirmed_at` is when the updater's result file said the build is kept.
CREATE TABLE deploys (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    commit_sha TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('fetch', 'drain', 'yardd', 'workers', 'caps')),
    request INTEGER NOT NULL DEFAULT 0 CHECK (request >= 0),
    caps TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    confirmed_at INTEGER,
    ended_at INTEGER,
    outcome TEXT
) STRICT;

-- One deploy at a time.
CREATE UNIQUE INDEX deploys_running ON deploys (ended_at IS NULL) WHERE ended_at IS NULL;
