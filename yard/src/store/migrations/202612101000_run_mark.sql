-- A ticket's `run` mark (`docs/design/parks.md`, "Tickets no lane works";
-- ticket 378): roles work it by hand, and no lane is placed or job started
-- on it. 0 is unmarked.
ALTER TABLE tickets ADD COLUMN run_mark INTEGER NOT NULL DEFAULT 0;
