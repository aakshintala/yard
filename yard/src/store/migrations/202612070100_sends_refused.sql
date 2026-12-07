-- How many messages a builtin job's supervisor refused on its `ctl`
-- socket because they came from the job's own user
-- (docs/design/harness.md section 2, "The path"). NULL on a job through
-- delegate and on rows from before this column. No backfill.
ALTER TABLE jobs ADD COLUMN sends_refused INTEGER;
