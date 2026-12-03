-- Who made a decision and when it was ratified. `decided_by` is the role that
-- decided; earlier rows do not record it and stay null. Every earlier
-- ratification was recorded with the decision, so `ratified_at` is its `at`.
ALTER TABLE decisions ADD COLUMN decided_by TEXT;
ALTER TABLE decisions ADD COLUMN ratified_at INTEGER;
UPDATE decisions SET ratified_at = at WHERE ratified_by IS NOT NULL;
