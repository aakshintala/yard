-- A ticket's review tier, set at creation and changed by a role through
-- `yard ticket tier`. Existing tickets read as normal.
ALTER TABLE tickets ADD COLUMN tier TEXT NOT NULL DEFAULT 'normal'
    CHECK (tier IN ('small', 'normal', 'deep'));
