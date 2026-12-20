-- t-1156: an activation may declare its own end with `yard activation end
-- --settled` or `--waiting-on <name>`, each with a one-line `--why`
-- (roles.md, How an activation ends; D-1156-1). The last declaration
-- stands: `declared` is the end it asks for, `declared_on` the name it
-- waits on, `declared_why` its line and `declared_at` when it was made.
ALTER TABLE activations ADD COLUMN declared TEXT CHECK (declared IN ('settled', 'waiting'));
ALTER TABLE activations ADD COLUMN declared_on TEXT;
ALTER TABLE activations ADD COLUMN declared_why TEXT;
ALTER TABLE activations ADD COLUMN declared_at INTEGER;
