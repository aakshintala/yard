-- Issues in, tickets out (`docs/design/move.md`, section 5). `claimed_until`
-- (milliseconds) is set while one sync files the ticket's issue, so a second
-- sync, in another connection, leaves the ticket alone; a sync that stopped
-- leaves a claim that runs out.
ALTER TABLE issue_published ADD COLUMN claimed_until INTEGER;
