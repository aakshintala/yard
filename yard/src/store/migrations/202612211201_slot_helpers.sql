-- t-1224: a helper job started with `yard job run --slot` runs on a host
-- that builds `slot_repo`, `slot_host`, in a fresh worktree of the repo's
-- base branch, and takes build slots there with `yard slot run`
-- (harness.md section 1). `slot_removed_at` is set once that worktree is
-- removed after the job ended. All three are NULL for every other job.
ALTER TABLE jobs ADD COLUMN slot_repo TEXT;
ALTER TABLE jobs ADD COLUMN slot_host TEXT;
ALTER TABLE jobs ADD COLUMN slot_removed_at INTEGER;
