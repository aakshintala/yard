-- The reason a start hold was set for, from `yard ticket hold --why`
-- (move.md, section 3); NULL when none was given.
ALTER TABLE holds ADD COLUMN why TEXT;
