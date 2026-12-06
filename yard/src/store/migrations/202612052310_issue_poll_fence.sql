-- The `only_label` a repo's poll cursor was kept under (move.md section 5).
-- Issues the fence left out moved the cursor past them, so a poll under a
-- different fence (the key removed, or changed) starts over instead.
ALTER TABLE issue_polls ADD COLUMN only_label TEXT;
