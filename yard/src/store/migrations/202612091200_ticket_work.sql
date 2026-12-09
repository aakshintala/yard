-- The piece of work a ticket belongs to (docs/design/console-api.md,
-- Amendment 13): `yard ticket new --work <slug>` and `yard ticket edit
-- --work <slug>`. Optional; NULL for a ticket in none. System groups the
-- running tickets by it.
ALTER TABLE tickets ADD COLUMN work INTEGER REFERENCES works(id);
