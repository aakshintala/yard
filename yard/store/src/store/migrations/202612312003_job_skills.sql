-- The skills a job was given (docs/design/skills.md): its node, the pack
-- version and the named skills as JSON. NULL for a job whose node names none.
ALTER TABLE jobs ADD COLUMN skills TEXT;
