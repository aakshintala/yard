-- Why a ticket waited (docs/design/worker.md, section 6b): one row per
-- stretch a ready ticket spent waiting, with the one limit that held it. A
-- ticket has at most one open row (`ended_at` null).
CREATE TABLE ticket_waits (
    id         INTEGER PRIMARY KEY,
    ticket     INTEGER NOT NULL,
    reason     TEXT    NOT NULL,
    host       TEXT,
    cause      TEXT,
    detail     TEXT,
    holds_lane INTEGER NOT NULL CHECK (holds_lane IN (0, 1)),
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;

CREATE UNIQUE INDEX ticket_waits_open ON ticket_waits (ticket) WHERE ended_at IS NULL;
CREATE INDEX ticket_waits_ended ON ticket_waits (ended_at);

-- One row per run of `yardd`: what time it recorded, from its first tick to
-- the last time it was seen (each tick, and each write of `ticket_waits`).
CREATE TABLE yardd_runs (
    id            INTEGER PRIMARY KEY,
    started_at    INTEGER NOT NULL,
    first_tick_at INTEGER,
    last_seen_at  INTEGER NOT NULL
) STRICT;

-- Where the daily delete of `ticket_waits` last cut: `held_from` is never
-- earlier. One row; the cut only moves forward.
CREATE TABLE ticket_waits_cut (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    cut_at INTEGER NOT NULL
) STRICT;
