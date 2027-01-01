-- What the issue sync and the dispatcher's tick look at, so neither rereads
-- closed tickets (t-3478). All derived from tickets, issue_published, events,
-- check_receipts and jobs.
-- No trigger here uses OR IGNORE or OR REPLACE: the outer statement's
-- conflict rule would replace it.

-- The linked tickets whose issue may differ from what yard last wrote to it.
-- `id` is a generation: each change gives the ticket a new, never reused one,
-- so a sync takes away only the mark it read.
CREATE TABLE issue_marks (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket INTEGER NOT NULL UNIQUE REFERENCES tickets (id) ON DELETE CASCADE,
    repo   TEXT    NOT NULL
) STRICT;
CREATE INDEX issue_marks_repo ON issue_marks (repo, ticket);

INSERT INTO issue_marks (ticket, repo)
SELECT id, repo FROM tickets WHERE github_issue IS NOT NULL AND NOT internal ORDER BY id;

CREATE TRIGGER issue_mark_ticket_made AFTER INSERT ON tickets
WHEN NEW.github_issue IS NOT NULL AND NOT NEW.internal BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.id;
    INSERT INTO issue_marks (ticket, repo) VALUES (NEW.id, NEW.repo);
END;

CREATE TRIGGER issue_mark_ticket_changed
AFTER UPDATE OF title, body, labels, milestone, state, repo, internal, github_issue ON tickets
WHEN OLD.title <> NEW.title OR OLD.body <> NEW.body OR OLD.labels <> NEW.labels
    OR OLD.milestone IS NOT NEW.milestone OR OLD.state <> NEW.state OR OLD.repo <> NEW.repo
    OR OLD.internal <> NEW.internal OR OLD.github_issue IS NOT NEW.github_issue
BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT NEW.id, NEW.repo WHERE NEW.github_issue IS NOT NULL AND NOT NEW.internal;
END;

-- A close note becomes owed with this event.
CREATE TRIGGER issue_mark_note_owed AFTER INSERT ON events
WHEN NEW.name = 'after_merge.done' BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

-- The poll records here what GitHub holds, which a publish then puts back.
CREATE TRIGGER issue_mark_published_made AFTER INSERT ON issue_published BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

CREATE TRIGGER issue_mark_published_changed
AFTER UPDATE OF title, body, labels, milestone ON issue_published
WHEN OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body OR OLD.labels IS NOT NEW.labels
    OR OLD.milestone IS NOT NEW.milestone
BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

-- The worktrees host checks may have left: a ticket and a host, open tickets
-- included, until `after_merge.check_worktree_removed` names both. `made` is 1
-- when a `host_check.worktree_made` or a receipt shows the checkout, and 0 when
-- the ticket only ran a check job in a repo of `check_sweep_repos`.
CREATE TABLE check_worktrees_left (
    host   TEXT    NOT NULL,
    made   INTEGER NOT NULL CHECK (made IN (0, 1)),
    ticket INTEGER NOT NULL REFERENCES tickets (id),
    PRIMARY KEY (host, made, ticket)
) STRICT, WITHOUT ROWID;
CREATE INDEX check_worktrees_left_made ON check_worktrees_left (host) WHERE made = 1;

-- The repos whose `host_checks` named `host` at the last sweep. Written by the
-- sweep, which fills the `made = 0` rows of a repo it adds.
CREATE TABLE check_sweep_repos (
    repo TEXT NOT NULL,
    host TEXT NOT NULL,
    PRIMARY KEY (repo, host)
) STRICT, WITHOUT ROWID;
CREATE INDEX check_sweep_repos_host ON check_sweep_repos (host);

INSERT INTO check_worktrees_left (host, made, ticket)
SELECT host, 1, ticket FROM (
    SELECT json_extract(payload, '$.host') AS host, ticket_id AS ticket FROM events
    WHERE name = 'host_check.worktree_made' AND json_type(payload, '$.host') = 'text'
    UNION
    SELECT c.host, r.ticket_id FROM check_receipts c
    JOIN jobs j ON j.id = c.job JOIN runs r ON r.id = j.run_id
) made
WHERE NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = made.ticket
    AND e.name = 'after_merge.check_worktree_removed'
    AND json_extract(e.payload, '$.host') = made.host);

CREATE TRIGGER check_worktree_left_made AFTER INSERT ON events
WHEN NEW.name = 'host_check.worktree_made' AND json_type(NEW.payload, '$.host') = 'text' BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = json_extract(NEW.payload, '$.host') AND made IN (0, 1) AND ticket = NEW.ticket_id;
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT json_extract(NEW.payload, '$.host'), 1, NEW.ticket_id
    WHERE NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = NEW.ticket_id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = json_extract(NEW.payload, '$.host'));
END;

CREATE TRIGGER check_worktree_left_removed AFTER INSERT ON events
WHEN NEW.name = 'after_merge.check_worktree_removed' BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = json_extract(NEW.payload, '$.host') AND made IN (0, 1) AND ticket = NEW.ticket_id;
END;

CREATE TRIGGER check_worktree_left_receipt AFTER INSERT ON check_receipts BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = NEW.host AND made IN (0, 1) AND ticket =
        (SELECT r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id WHERE j.id = NEW.job);
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT NEW.host, 1, r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id
    WHERE j.id = NEW.job
      AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = r.ticket_id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = NEW.host);
END;

-- A forgotten receipt leaves the ticket listed only by what else shows it.
CREATE TRIGGER check_worktree_left_receipt_gone AFTER DELETE ON check_receipts
WHEN NOT EXISTS (
    SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN events e ON e.ticket_id = r.ticket_id AND e.name = 'host_check.worktree_made'
    WHERE j.id = OLD.job AND json_extract(e.payload, '$.host') = OLD.host)
  AND NOT EXISTS (
    SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN runs r2 ON r2.ticket_id = r.ticket_id JOIN jobs j2 ON j2.run_id = r2.id
    JOIN check_receipts c ON c.job = j2.id
    WHERE j.id = OLD.job AND c.host = OLD.host)
BEGIN
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT l.host, 0, l.ticket FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN check_worktrees_left l ON l.host = OLD.host AND l.made = 1 AND l.ticket = r.ticket_id
    JOIN tickets t ON t.id = l.ticket
    JOIN check_sweep_repos s ON s.repo = t.repo AND s.host = l.host
    WHERE j.id = OLD.job AND j.kind = 'check';
    DELETE FROM check_worktrees_left WHERE host = OLD.host AND made = 1 AND ticket =
        (SELECT r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id WHERE j.id = OLD.job);
END;

CREATE TRIGGER check_worktree_left_job AFTER INSERT ON jobs
WHEN NEW.kind = 'check' AND NEW.run_id IS NOT NULL BEGIN
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT s.host, 0, t.id FROM runs r JOIN tickets t ON t.id = r.ticket_id
    JOIN check_sweep_repos s ON s.repo = t.repo
    WHERE r.id = NEW.run_id
      AND NOT EXISTS (SELECT 1 FROM check_worktrees_left l
        WHERE l.host = s.host AND l.made IN (0, 1) AND l.ticket = t.id)
      AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = s.host);
END;

-- The activations a tick reads, a few of very many.
CREATE INDEX activations_active ON activations (id) WHERE state IN ('queued', 'running');
