-- The ticket's last event `seq` when each decision was recorded, so a
-- decision orders against the record's events where a clock cannot (#274).
-- NULL for a decision recorded before this column.
ALTER TABLE decisions ADD COLUMN after_seq INTEGER;
