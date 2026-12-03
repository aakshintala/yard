-- The provider a job's model draws on and the entry's spend weight, recorded
-- when the job starts (docs/design/models.md). Empty for a check and for jobs
-- from before; the spend brake counts a job with no weight at weight 1.
ALTER TABLE jobs ADD COLUMN provider TEXT;
ALTER TABLE jobs ADD COLUMN weight INTEGER;
