-- t-1189: the closed tickets with no closing event come last on the Done
-- page. They are kept here, so a short page does not look at every closed
-- ticket to find them.
CREATE TABLE closed_unstamped (ticket_id INTEGER PRIMARY KEY) STRICT;

INSERT INTO closed_unstamped (ticket_id)
SELECT t.id FROM tickets t
WHERE t.state = 'closed'
  AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
                  AND e.name IN ('after_merge.done', 'close.requested'));

CREATE TRIGGER closed_unstamped_closed AFTER UPDATE OF state ON tickets
WHEN NEW.state = 'closed' AND OLD.state <> 'closed'
BEGIN
    INSERT OR IGNORE INTO closed_unstamped (ticket_id)
    SELECT NEW.id WHERE NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = NEW.id
                  AND e.name IN ('after_merge.done', 'close.requested'));
END;

CREATE TRIGGER closed_unstamped_inserted AFTER INSERT ON tickets
WHEN NEW.state = 'closed'
BEGIN
    INSERT OR IGNORE INTO closed_unstamped (ticket_id)
    SELECT NEW.id WHERE NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = NEW.id
                  AND e.name IN ('after_merge.done', 'close.requested'));
END;

CREATE TRIGGER closed_unstamped_reopened AFTER UPDATE OF state ON tickets
WHEN OLD.state = 'closed' AND NEW.state <> 'closed'
BEGIN
    DELETE FROM closed_unstamped WHERE ticket_id = NEW.id;
END;

CREATE TRIGGER closed_unstamped_stamped AFTER INSERT ON events
WHEN NEW.name IN ('after_merge.done', 'close.requested')
BEGIN
    DELETE FROM closed_unstamped WHERE ticket_id = NEW.ticket_id;
END;
