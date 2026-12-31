-- A derived close order lets both global and repository Done pages seek
-- directly to their rows. The events and tickets remain the source of truth.
CREATE TABLE closed_order (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    repo TEXT NOT NULL,
    at INTEGER NOT NULL
) STRICT;
CREATE INDEX closed_order_repo ON closed_order (repo, at, ticket);
CREATE INDEX closed_order_time ON closed_order (at, ticket);

INSERT INTO closed_order (ticket, repo, at)
SELECT t.id, t.repo, COALESCE((SELECT e.at FROM events e
    WHERE e.ticket_id = t.id AND e.name IN ('after_merge.done', 'close.requested')
    ORDER BY e.seq DESC LIMIT 1), 0)
FROM tickets t WHERE t.state = 'closed';

CREATE TRIGGER closed_order_inserted AFTER INSERT ON tickets
WHEN NEW.state = 'closed'
BEGIN
    INSERT INTO closed_order (ticket, repo, at)
    VALUES (NEW.id, NEW.repo, COALESCE((SELECT e.at FROM events e
        WHERE e.ticket_id = NEW.id AND e.name IN ('after_merge.done', 'close.requested')
        ORDER BY e.seq DESC LIMIT 1), 0));
END;
CREATE TRIGGER closed_order_closed AFTER UPDATE OF state ON tickets
WHEN NEW.state = 'closed' AND OLD.state <> 'closed'
BEGIN
    INSERT INTO closed_order (ticket, repo, at)
    VALUES (NEW.id, NEW.repo, COALESCE((SELECT e.at FROM events e
        WHERE e.ticket_id = NEW.id AND e.name IN ('after_merge.done', 'close.requested')
        ORDER BY e.seq DESC LIMIT 1), 0));
END;
CREATE TRIGGER closed_order_reopened AFTER UPDATE OF state ON tickets
WHEN OLD.state = 'closed' AND NEW.state <> 'closed'
BEGIN
    DELETE FROM closed_order WHERE ticket = NEW.id;
END;
CREATE TRIGGER closed_order_repo_changed AFTER UPDATE OF repo ON tickets
WHEN NEW.state = 'closed'
BEGIN
    UPDATE closed_order SET repo = NEW.repo WHERE ticket = NEW.id;
END;
CREATE TRIGGER closed_order_stamped AFTER INSERT ON events
WHEN NEW.name IN ('after_merge.done', 'close.requested')
BEGIN
    UPDATE closed_order SET at = NEW.at WHERE ticket = NEW.ticket_id;
END;

DROP TRIGGER closed_unstamped_closed;
DROP TRIGGER closed_unstamped_inserted;
DROP TRIGGER closed_unstamped_reopened;
DROP TRIGGER closed_unstamped_stamped;
DROP TABLE closed_unstamped;
