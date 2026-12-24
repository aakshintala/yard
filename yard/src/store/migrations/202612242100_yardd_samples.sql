-- `yardd`'s own memory and processor use over time (contracts.md, Service),
-- kept 28 days. `run_started` is when the run of yardd that took the sample
-- started. A figure that could not be read, and a run's first `cpu_percent`,
-- are NULL.
CREATE TABLE yardd_samples (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    run_started INTEGER NOT NULL,
    now_bytes INTEGER,
    peak_bytes INTEGER,
    cpu_percent REAL
) STRICT;

CREATE INDEX yardd_samples_at ON yardd_samples (at);
