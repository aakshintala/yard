-- Dispatch stops: `jobs` is every job counted in the run so far, as ids
-- joined by commas, so a job offered again after another one was counted
-- is not counted twice. `job` stays the last one counted.
ALTER TABLE dispatch_streaks ADD COLUMN jobs TEXT NOT NULL DEFAULT '';
