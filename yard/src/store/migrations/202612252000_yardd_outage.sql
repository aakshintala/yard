-- The last gap of more than an hour in which yardd ran nothing (identities.md
-- section 3, "Sleep and restarts"): one row, replaced by each longer gap, and
-- shown until 24 hours after `to_ms`.
CREATE TABLE yardd_outage (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    from_ms INTEGER NOT NULL,
    to_ms   INTEGER NOT NULL
) STRICT;
