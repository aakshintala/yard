-- `count:<n>` commitments (roles.md section 2a): the SELECT, the last number
-- and when it was read, checks failed in a row, and whether it may fire. All
-- NULL on every other commitment.
ALTER TABLE commitments ADD COLUMN count_query TEXT;
ALTER TABLE commitments ADD COLUMN count_last INTEGER;
ALTER TABLE commitments ADD COLUMN count_read_at INTEGER;
ALTER TABLE commitments ADD COLUMN count_failures INTEGER;
ALTER TABLE commitments ADD COLUMN count_armed INTEGER;
