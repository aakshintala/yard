-- The job cap a role set with `yard caps --jobs` (worker.md section 6a):
-- model jobs at once on the host. A host with no row has none set, and the
-- host's `[hosts.<name>] jobs`, else its lane cap, holds. Kept apart from
-- `slots`, whose row holds the lane and build caps a role set: setting the
-- jobs alone must not freeze the configured lanes and builds as a role's.
CREATE TABLE job_caps (
    host TEXT    PRIMARY KEY,
    jobs INTEGER NOT NULL CHECK (jobs >= 0)
) STRICT, WITHOUT ROWID;
