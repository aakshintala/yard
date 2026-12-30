-- Daily speed figures (contracts.md, Service). `source` and `device` leave
-- room for another source, the app, and its device kinds.
CREATE TABLE speed_figures (
    day TEXT NOT NULL,
    source TEXT NOT NULL,
    device TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    value REAL,
    samples INTEGER NOT NULL,
    few INTEGER NOT NULL,
    PRIMARY KEY (day, source, device, name)
) STRICT;

-- The requests of one day by kind, added to every 5 minutes, so a restart
-- loses at most that much of a day's figures.
CREATE TABLE request_days (
    day TEXT NOT NULL,
    kind TEXT NOT NULL,
    tally TEXT NOT NULL,
    PRIMARY KEY (day, kind)
) STRICT;
