-- repos.md section 6: each build that held a slot, kept after its hold is
-- dropped, so GET /api/system can give a week's checks, waits, slot time and
-- peak memory per repo and host. `kind` is `check` for a conductor check and
-- `job` for a `yard slot run`. Times are ms on the store's clock: `waited_ms`
-- how long the take waited for the slot, `taken_ms` and `freed_ms` when the
-- slot was taken and freed (empty while held). `run_ms` and `base_ms` are a
-- check's own run and its base run; `peak_mem_mb` the most the build's
-- process group held at once, empty when it ended before its first sample.
CREATE TABLE builds (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL,
    host TEXT NOT NULL,
    repo TEXT NOT NULL,
    ticket INTEGER,
    kind TEXT NOT NULL CHECK (kind IN ('check', 'job')),
    waited_ms INTEGER,
    taken_ms INTEGER NOT NULL,
    freed_ms INTEGER,
    run_ms INTEGER,
    base_ms INTEGER,
    peak_mem_mb INTEGER
);
CREATE INDEX builds_taken ON builds (taken_ms);
CREATE INDEX builds_key ON builds (key);
