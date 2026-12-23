-- Yard's own repo as the deploy began (docs/design/worker.md, section 9a): a
-- deploy uses it to its end, over a config reload and a restart of yardd.
-- Null in a row from before this migration, and in a rollback that began
-- with several repos served and none named as yard's.
ALTER TABLE deploys ADD COLUMN own_repo TEXT;
