-- The tier a job's model was picked under, so the spend brake can estimate
-- a job with no cost at the median of its step and tier (docs/design/models.md
-- section 3). Empty for a check and for jobs from before, which fall back to
-- the step's median across tiers. The entry's spend weight is gone: the
-- brake counts cost.
ALTER TABLE jobs ADD COLUMN tier TEXT;
ALTER TABLE jobs DROP COLUMN weight;
