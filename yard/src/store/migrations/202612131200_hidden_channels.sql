-- Hidden channels (`docs/design/console-api.md`, Amendment 2026-12-06 (10),
-- ticket 39). `hidden` is set by the owner's Hide and cleared by "Show in
-- sidebar", and set by `yardd` when a piece of work finishes. Stored on the
-- work so every device agrees.
--
-- `finish_hidden` is the `last_at` the work had when `yardd` last hid it for
-- finishing: `yardd` hides a finished work once per finish, so a work the
-- owner shows again stays shown until a thread starts in it and it finishes
-- again. Null until `yardd` has hidden it.
ALTER TABLE works ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1));
ALTER TABLE works ADD COLUMN finish_hidden INTEGER;
