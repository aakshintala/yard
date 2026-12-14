-- repos.md section 6: each build that held a slot, kept after its hold is
-- dropped, so GET /api/system can give a week's checks, waits, slot time and
-- peak memory per repo and host. `kind` is `check` for a conductor check and
-- `job` for a `yard slot run`. Times are ms on the store's clock: `waited_ms`
-- how long the take waited for the slot, `taken_ms` and `freed_ms` when the
-- slot was taken and freed (empty while held). `run_ms` and `base_ms` are a
-- check's own run and its base run. `peak_mem_mb` is the most the build's
-- process group held at once, `rerun_peak_mem_mb` and `base_peak_mem_mb` the
-- same for a check's rerun and base run, which run in the same slot; each is
-- empty when its run ended before its first sample. `slot` is the slot's
-- number, and `claimed_ms` when a `yard slot run`'s guard claimed the slot:
-- empty for a hold given back unclaimed, which ran nothing.
CREATE TABLE builds (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL,
    host TEXT NOT NULL,
    repo TEXT NOT NULL,
    ticket INTEGER,
    kind TEXT NOT NULL CHECK (kind IN ('check', 'job')),
    slot INTEGER NOT NULL,
    waited_ms INTEGER,
    taken_ms INTEGER NOT NULL,
    claimed_ms INTEGER,
    freed_ms INTEGER,
    run_ms INTEGER,
    base_ms INTEGER,
    peak_mem_mb INTEGER,
    rerun_peak_mem_mb INTEGER,
    base_peak_mem_mb INTEGER
);
CREATE INDEX builds_taken ON builds (taken_ms);
CREATE INDEX builds_key ON builds (key);

-- Each change of a host's effective builds cap, so a week's slot use is
-- measured against the slots the host had, not the ones it has now. `cap` is
-- the cap in effect from `at_ms` on the store's clock until the next row.
CREATE TABLE build_caps (
    id INTEGER PRIMARY KEY,
    host TEXT NOT NULL,
    cap INTEGER NOT NULL,
    at_ms INTEGER NOT NULL
);
CREATE INDEX build_caps_host ON build_caps (host, id);
