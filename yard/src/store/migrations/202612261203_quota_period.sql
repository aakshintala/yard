-- How long a limit's period is, in minutes, as the feed's `periodMinutes`
-- gives it (models.md, section 2). NULL where the feed gives none, and on a
-- provider's own reading and a job's: a pick then reads the length from a
-- daily, weekly or monthly in the limit's key or label.
ALTER TABLE quota_readings ADD COLUMN period_minutes INTEGER;
-- The feed's percent left in hundredths, its fraction kept for the pace
-- (left_pct keeps the whole part). NULL on a job's reading.
ALTER TABLE quota_readings ADD COLUMN left_hundredths INTEGER;
