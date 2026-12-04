-- Descriptions D3 (docs/design/descriptions.md): `yard ticket edit` changes
-- an open ticket's title or body. Each ticket has a revision, 1 when filed
-- and raised by each edit; an edit names the revision it read, so two edits
-- from one revision cannot both win.
ALTER TABLE tickets ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;
