-- review-rounds.md, section 1j (t-554): each finding's severity, chosen by
-- the reviewer. NULL, on a finding recorded before this column, reads as
-- `blocks`: only blocking findings go to a fix round and hold the merge.
ALTER TABLE findings ADD COLUMN severity TEXT
    CHECK (severity IS NULL OR severity IN ('blocks', 'note'));
