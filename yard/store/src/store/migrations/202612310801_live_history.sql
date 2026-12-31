-- The history yardd read before this run started; NULL is a legacy run.
ALTER TABLE yardd_runs ADD COLUMN live_history TEXT;
