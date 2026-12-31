-- What yardd was doing in each five minutes, by kind, with its memory (t-3305).
CREATE TABLE yardd_work (
    at INTEGER NOT NULL,
    run_started INTEGER NOT NULL,
    kinds TEXT NOT NULL,
    PRIMARY KEY (at, run_started)
) STRICT;
