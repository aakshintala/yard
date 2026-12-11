-- The version of the `yardd` binary each run ran (console-api.md, Amendment
-- 23, D-489-1): System's `deployed` is the start of the earliest run with the
-- running version. Null for a run recorded before now.
ALTER TABLE yardd_runs ADD COLUMN version TEXT;
