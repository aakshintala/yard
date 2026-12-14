-- repos.md, Amendment 2026-12-12: when each held slot's build started, so a
-- restart of yardd keeps the 30 seconds between build starts on a host. A
-- check starts as its slot is taken; a `yard slot run` when its guard claims
-- the slot, and until then the column is empty.
ALTER TABLE slot_holds ADD COLUMN started_ms INTEGER;
