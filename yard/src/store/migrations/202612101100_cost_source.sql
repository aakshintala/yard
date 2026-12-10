-- Where an ended job's cost came from: `reported` by its harness,
-- `estimated` by the runner from its token counts, or `none` when it has no
-- cost, so a job with no cost says so. NULL on a job ended before this
-- column: `yard status` counts those apart as `before_source`. No backfill.
ALTER TABLE jobs ADD COLUMN cost_source TEXT;
