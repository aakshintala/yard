-- A ticket's `not-harness:<name>` marks (`docs/design/move.md`, section 9;
-- ticket V4b): the harnesses every job of the ticket skips, as a JSON array
-- of names, sorted. `[]` is unmarked.
ALTER TABLE tickets ADD COLUMN not_harness TEXT NOT NULL DEFAULT '[]';
