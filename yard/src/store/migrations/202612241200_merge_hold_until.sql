-- The trigger that clears a merge hold (move.md, "Merge holds"), as a
-- stop's `park_untils` row: `until_seq` and `until_post` are the newest event
-- and post when it was set, `until_met_at` when a fact the tables do not keep
-- or order was met, `until_never_at` when it could no longer fire.
ALTER TABLE merge_holds ADD COLUMN until_trigger TEXT;
ALTER TABLE merge_holds ADD COLUMN until_seq INTEGER;
ALTER TABLE merge_holds ADD COLUMN until_post INTEGER;
ALTER TABLE merge_holds ADD COLUMN until_met_at INTEGER;
ALTER TABLE merge_holds ADD COLUMN until_never_at INTEGER;
