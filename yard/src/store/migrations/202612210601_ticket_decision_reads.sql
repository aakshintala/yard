-- Scope amendment reads to one ticket before reading decision bodies.
-- Also serves ticket_decision_posts, so unrelated tickets add no scan.
CREATE INDEX posts_ticket_decisions ON posts (ticket, id) WHERE kind = 'decision';
