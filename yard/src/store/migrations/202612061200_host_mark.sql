-- A ticket's `host:` mark (`docs/design/identities.md`, section 3; ticket
-- 12): the one host it runs on, set by `yard ticket mark <id> host:<name>`.
-- NULL is unmarked: any host that does not take only marked tickets may run it.
ALTER TABLE tickets ADD COLUMN host_mark TEXT;
-- The last event a claim had seen when it was taken: a mark set or cleared
-- after it bars the claim's work on a host that takes only marked tickets,
-- where a mark before it does not. A claim held at this migration has seen
-- every event so far.
ALTER TABLE claims ADD COLUMN seen_seq INTEGER NOT NULL DEFAULT 0;
UPDATE claims SET seen_seq = (SELECT COALESCE(MAX(seq), 0) FROM events);
