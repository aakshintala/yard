-- The reader names the feed gives a quota's reading (models.md, section 2):
-- the provider's `name` and the quota's `label`. NULL where the feed gives
-- none, and on a provider's own reading and a job's: Fuel then makes the
-- name from the id or key.
ALTER TABLE quota_readings ADD COLUMN service TEXT;
ALTER TABLE quota_readings ADD COLUMN label TEXT;
