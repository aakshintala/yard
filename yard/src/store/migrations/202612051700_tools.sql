-- Tools versions (`docs/design/worker.md`, section 9; ticket W8).
-- `tools_wanted` holds one row per deploy of the tools repo, numbered in
-- order: appended in the `merge.done` transaction of a ticket in that repo,
-- or by `yard tools deploy <sha>`. yardd sends the newest to each worker.
-- `tools_deployed` marks a deploy whose note is posted, with the hosts that
-- had not answered. `job_tools` holds the version each job runs with and the
-- harnesses on its host whose skills it does not pin. `moving` holds a
-- `yard job retool` asked for and not yet recorded: written before the
-- worker moves the link, cleared when the move is recorded, so a move that
-- died between the two is found and recorded after.
CREATE TABLE tools_wanted (
    n      INTEGER PRIMARY KEY AUTOINCREMENT,
    repo   TEXT    NOT NULL,
    sha    TEXT    NOT NULL,
    ticket INTEGER REFERENCES tickets (id),
    pr     INTEGER,
    by     TEXT    NOT NULL,
    at     INTEGER NOT NULL
) STRICT;
CREATE TABLE tools_deployed (
    n          INTEGER PRIMARY KEY REFERENCES tools_wanted (n),
    unanswered TEXT    NOT NULL,
    at         INTEGER NOT NULL
) STRICT;
CREATE TABLE job_tools (
    job_id   INTEGER PRIMARY KEY REFERENCES jobs (id),
    version  TEXT    NOT NULL,
    unpinned TEXT    NOT NULL DEFAULT '[]',
    moving   TEXT
) STRICT;
