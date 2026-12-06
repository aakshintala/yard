-- The job cap a role set with `yard caps --jobs` (worker.md section 6a):
-- model jobs at once on the host. Null when none was set, and the host's
-- `[hosts.<name>] jobs`, else its lane cap, holds.
ALTER TABLE slots ADD COLUMN job_cap INTEGER CHECK (job_cap >= 0);
