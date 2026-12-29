-- The reason an external hold was set with, from `yard ticket hold --why`
-- given with `--external` (move.md, section 3); NULL when none was given.
ALTER TABLE external_holds ADD COLUMN why TEXT;
