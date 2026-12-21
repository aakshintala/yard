-- t-1180: every ticket carries `summary`, one owner-facing line of at most
-- 140 bytes set at filing, and `visible`, whether the owner will notice the
-- change (descriptions.md, section 3). Tickets filed before it, and moved
-- ones, keep summary NULL and visible 0 until the one-off pass fills them.
ALTER TABLE tickets ADD COLUMN summary TEXT;
ALTER TABLE tickets ADD COLUMN visible INTEGER NOT NULL DEFAULT 0 CHECK (visible IN (0, 1));
