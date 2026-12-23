-- What `yard deploy rollback` needs (docs/design/worker.md, section 9a):
-- whether a deploy goes back to the build before, and the store's schema as
-- the deploy began, so a rollback can see that a migration ran since. A row
-- from before this migration has no schema: a migration, this one, ran since.
ALTER TABLE deploys ADD COLUMN rollback INTEGER NOT NULL DEFAULT 0;
ALTER TABLE deploys ADD COLUMN schema_before TEXT;
