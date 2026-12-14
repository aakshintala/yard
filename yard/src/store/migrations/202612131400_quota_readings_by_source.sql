-- models.md M3: a feed reading and a job's `depleted` are kept side by side,
-- one row each per provider, so the feed's reading stands again once the
-- job's reset passes.
CREATE TABLE quota_readings_by_source (
    provider  TEXT    NOT NULL,
    status    TEXT    NOT NULL
        CHECK (status IN ('healthy', 'warning', 'critical', 'depleted', 'unknown')),
    left_pct  INTEGER,
    resets_at INTEGER,
    at        INTEGER NOT NULL,
    source    TEXT    NOT NULL CHECK (source IN ('feed', 'job')),
    PRIMARY KEY (provider, source)
) STRICT;
INSERT INTO quota_readings_by_source SELECT provider, status, left_pct, resets_at, at, source
    FROM quota_readings;
DROP TABLE quota_readings;
ALTER TABLE quota_readings_by_source RENAME TO quota_readings;
