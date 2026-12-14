-- repos.md, Amendment 2026-12-12: each host's CPU pressure, sampled at most
-- once a minute from its latest reading, for `GET /api/system`'s median and
-- 90th percentile over the last 7 days. Older samples are deleted as new
-- ones are written.
CREATE TABLE cpu_readings (
    host TEXT NOT NULL,
    at INTEGER NOT NULL,
    pressure INTEGER NOT NULL CHECK (pressure >= 0)
);
CREATE INDEX cpu_readings_host_at ON cpu_readings (host, at);
