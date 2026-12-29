-- Ticket edit Activity and repo label choices without scanning ticket history.
CREATE INDEX owner_ticket_edits_at ON events(at)
    WHERE name = 'ticket.edited' AND json_extract(payload, '$.by') = 'owner';

CREATE TABLE repo_ticket_labels (
    repo TEXT NOT NULL,
    label TEXT NOT NULL,
    uses INTEGER NOT NULL,
    PRIMARY KEY (repo, label)
) STRICT;

INSERT INTO repo_ticket_labels(repo, label, uses)
SELECT t.repo, j.value, COUNT(DISTINCT t.id)
FROM tickets t, json_each(t.labels) j
GROUP BY t.repo, j.value;

CREATE TRIGGER repo_ticket_labels_insert AFTER INSERT ON tickets BEGIN
    INSERT INTO repo_ticket_labels(repo, label, uses)
    SELECT NEW.repo, value, 1 FROM json_each(NEW.labels) GROUP BY value
    ON CONFLICT(repo, label) DO UPDATE SET uses = uses + 1;
END;

CREATE TRIGGER repo_ticket_labels_delete AFTER DELETE ON tickets BEGIN
    UPDATE repo_ticket_labels SET uses = uses - 1
    WHERE repo = OLD.repo AND label IN (SELECT value FROM json_each(OLD.labels));
    DELETE FROM repo_ticket_labels WHERE uses = 0;
END;

CREATE TRIGGER repo_ticket_labels_update AFTER UPDATE OF repo, labels ON tickets BEGIN
    UPDATE repo_ticket_labels SET uses = uses - 1
    WHERE repo = OLD.repo AND label IN (SELECT value FROM json_each(OLD.labels));
    DELETE FROM repo_ticket_labels WHERE uses = 0;
    INSERT INTO repo_ticket_labels(repo, label, uses)
    SELECT NEW.repo, value, 1 FROM json_each(NEW.labels) GROUP BY value
    ON CONFLICT(repo, label) DO UPDATE SET uses = uses + 1;
END;
