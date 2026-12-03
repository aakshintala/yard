-- The ticket's latest event seq when the run started, so runs order against
-- events (`unparked`) without comparing timestamps. Empty for runs from before.
ALTER TABLE runs ADD COLUMN after_seq INTEGER;
