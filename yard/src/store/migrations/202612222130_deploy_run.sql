-- What yardd's own run of a deploy needs over a restart
-- (docs/design/worker.md, section 9a): the hosts left out of it, when its
-- step and its drain began, and whether yardd chose to `keep` or `undo` the
-- new build, recorded before the update helper is asked.
ALTER TABLE deploys ADD COLUMN without TEXT NOT NULL DEFAULT '[]';
ALTER TABLE deploys ADD COLUMN step_at INTEGER;
ALTER TABLE deploys ADD COLUMN drained_at INTEGER;
ALTER TABLE deploys ADD COLUMN ending TEXT CHECK (ending IN ('keep', 'undo'));
