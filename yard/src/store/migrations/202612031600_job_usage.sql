-- Every count and the cost a job's record gives, beside `tokens` (input plus
-- output, kept so old rows stay comparable). NULL is unknown: a job from
-- before these columns, or a record that lacks the field. No backfill.
ALTER TABLE jobs ADD COLUMN input_tokens INTEGER;
ALTER TABLE jobs ADD COLUMN output_tokens INTEGER;
ALTER TABLE jobs ADD COLUMN cache_read_tokens INTEGER;
ALTER TABLE jobs ADD COLUMN cache_write_tokens INTEGER;
ALTER TABLE jobs ADD COLUMN cost_usd REAL;
ALTER TABLE jobs ADD COLUMN cost_estimated INTEGER;
