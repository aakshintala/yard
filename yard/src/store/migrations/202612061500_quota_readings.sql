-- Quota readings (`docs/design/models.md`, section 2; ticket M2): one row
-- per provider, so a restart does not forget a provider that refused a job.
-- `status` is the reading's own word; a `depleted` row from a job holds
-- until `resets_at`, after which the provider reads `unknown`.
CREATE TABLE quota_readings (
    provider  TEXT    PRIMARY KEY,
    status    TEXT    NOT NULL
        CHECK (status IN ('healthy', 'warning', 'critical', 'depleted', 'unknown')),
    left_pct  INTEGER,
    resets_at INTEGER,
    at        INTEGER NOT NULL,
    source    TEXT    NOT NULL CHECK (source IN ('feed', 'job'))
) STRICT;
