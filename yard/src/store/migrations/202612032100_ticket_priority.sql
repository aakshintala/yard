-- Order O1 (docs/design/order.md, sections 2 and 3). A ticket's priority:
-- `urgent`, `normal` or `low`. Every ticket filed before now is `normal`.
-- `priority_by` and `priority_why` say who set the level and why; both are
-- NULL for a level nobody set. `priority_at` is when the ticket's current
-- unbroken `urgent` stretch began, in Unix ms, and NULL when it is not urgent.
ALTER TABLE tickets ADD COLUMN priority TEXT NOT NULL DEFAULT 'normal';
ALTER TABLE tickets ADD COLUMN priority_by TEXT;
ALTER TABLE tickets ADD COLUMN priority_why TEXT;
ALTER TABLE tickets ADD COLUMN priority_at INTEGER;
