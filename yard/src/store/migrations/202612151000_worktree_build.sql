-- t-728 (repos.md section 6): the build output a model job left in its
-- lane's worktree, in MB, as its runner measured it when the job ended.
-- NULL for a job that was not measured: a repo whose `job_build_dir` is
-- `worktree`, a check, or a job from before this.
ALTER TABLE jobs ADD COLUMN worktree_build_mb INTEGER;
