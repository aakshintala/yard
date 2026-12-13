-- repos.md, Amendment 2026-12-12: when a host's latest build started, kept
-- apart from the holds, so a restart of yardd within 30 seconds of a build
-- that has since finished still spaces the next start.
CREATE TABLE host_build_starts (
    host TEXT PRIMARY KEY,
    started_ms INTEGER NOT NULL
);
INSERT INTO host_build_starts (host, started_ms)
    SELECT host, MAX(started_ms) FROM slot_holds
    WHERE started_ms IS NOT NULL GROUP BY host;
