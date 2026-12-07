-- Quiet close (docs/design/move.md, section 4a): when `yardd` last asked
-- GitHub for the base-branch runs since a `sighting` hold was set, so it
-- asks at most once a day a ticket. Null until it first asks; a hold set
-- again starts with none.
ALTER TABLE holds ADD COLUMN runs_asked_at INTEGER;
