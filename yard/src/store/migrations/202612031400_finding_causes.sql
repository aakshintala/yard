-- Each finding's current cause. NULL for a finding recorded before this
-- column, read as `implementation`. The events carry the history.
ALTER TABLE findings ADD COLUMN cause TEXT CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed'));
