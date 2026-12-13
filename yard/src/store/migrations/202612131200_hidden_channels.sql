-- Hidden channels (`docs/design/console-api.md`, Amendment 2026-12-06 (10),
-- ticket 39). `hidden` is set by the owner's Hide and cleared by "Show in
-- sidebar". Only the owner hides a channel. Stored on the work so every
-- device agrees.
ALTER TABLE works ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1));
