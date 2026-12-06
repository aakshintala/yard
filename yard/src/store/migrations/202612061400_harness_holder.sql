-- The step a `host:<name>:harness` holder waits at (D-164-1): the kind of
-- the job with no harness entry to run and the tier whose list it read, so
-- each tick can read that list again and end the wait on the tick its cause
-- goes. Null for a holder of any other condition.
ALTER TABLE condition_holders ADD COLUMN kind TEXT;
ALTER TABLE condition_holders ADD COLUMN tier TEXT;
-- The harnesses its ticket's marks skipped when it began to wait, as a JSON
-- list: with a mark gone, the wait may be over, which yardd reads from its
-- own state while the host's worker is not connected.
ALTER TABLE condition_holders ADD COLUMN skipped TEXT;
