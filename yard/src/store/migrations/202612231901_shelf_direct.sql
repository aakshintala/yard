-- A role's Direct shelf (console-api.md, The channel's shelf, D-1508-1): a
-- row has a `work`, a `direct` (the role) or neither (General), one row per
-- shelf and ref.
ALTER TABLE shelf_items ADD COLUMN direct TEXT CHECK (direct IS NULL OR work IS NULL);
DROP INDEX shelf_items_work_ref;
CREATE UNIQUE INDEX shelf_items_shelf_ref
    ON shelf_items (coalesce(work, ''), coalesce(direct, ''), ref);
