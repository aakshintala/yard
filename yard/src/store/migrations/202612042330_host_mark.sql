-- A ticket's `host:` mark (`docs/design/identities.md`, section 3; ticket
-- 12): the one host it runs on, set by `yard ticket mark <id> host:<name>`.
-- NULL is unmarked: any host that does not take only marked tickets may run it.
ALTER TABLE tickets ADD COLUMN host_mark TEXT;
