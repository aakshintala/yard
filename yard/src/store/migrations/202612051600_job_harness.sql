-- What a job on a builtin harness reports of its run
-- (docs/design/harness.md, section 1): the harness's session id, which
-- harness ran it, its version and the model id its stream gave, and how
-- many times a passing failure was retried. NULL on a job through
-- delegate and on rows from before these columns. No backfill.
ALTER TABLE jobs ADD COLUMN session_id TEXT;
ALTER TABLE jobs ADD COLUMN harness TEXT;
ALTER TABLE jobs ADD COLUMN harness_version TEXT;
ALTER TABLE jobs ADD COLUMN model_reported TEXT;
ALTER TABLE jobs ADD COLUMN retries INTEGER;
