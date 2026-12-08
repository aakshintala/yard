-- Search and query over the store (`docs/design/roles.md`, section 10,
-- "Looking things up"; ticket R18).
--
-- `search_text` is one full-text index over the text of posts, decisions,
-- journal lines, lessons and commitments. Its rowid is the record's id
-- times 8 plus a code for its kind (1 post, 2 decision, 3 journal line,
-- 4 lesson, 5 commitment), so a trigger finds a record's row by rowid.
-- The triggers below keep it in step in the transaction of each write;
-- the INSERTs at the end build it for the rows that exist.
--
-- `kind`, `name` (`P-12`, `D-3-1`, `J-4`, `L-5`, `C-6`), `role` (who wrote
-- it: a post's sender, a decision's maker), `ticket` and `at` are stored
-- beside the text, not indexed, for the filters of `yard search`.
CREATE VIRTUAL TABLE search_text USING fts5 (
    text,
    kind   UNINDEXED,
    name   UNINDEXED,
    role   UNINDEXED,
    ticket UNINDEXED,
    at     UNINDEXED
);

CREATE TRIGGER search_post_added AFTER INSERT ON posts BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;
CREATE TRIGGER search_post_changed AFTER UPDATE OF body, sender, ticket ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;
CREATE TRIGGER search_post_gone AFTER DELETE ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
END;

CREATE TRIGGER search_decision_added AFTER INSERT ON decisions BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (
        new.id * 8 + 2, new.text, 'decision',
        CASE WHEN new.ticket_id IS NULL THEN 'D-P' || new.topic || '-' || new.n
             ELSE 'D-' || new.ticket_id || '-' || new.n END,
        coalesce(new.decided_by, new.recorded_by), new.ticket_id, new.at
    );
END;
CREATE TRIGGER search_decision_changed AFTER UPDATE OF text, decided_by, recorded_by ON decisions BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 2;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (
        new.id * 8 + 2, new.text, 'decision',
        CASE WHEN new.ticket_id IS NULL THEN 'D-P' || new.topic || '-' || new.n
             ELSE 'D-' || new.ticket_id || '-' || new.n END,
        coalesce(new.decided_by, new.recorded_by), new.ticket_id, new.at
    );
END;
CREATE TRIGGER search_decision_gone AFTER DELETE ON decisions BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 2;
END;

CREATE TRIGGER search_journal_added AFTER INSERT ON journal BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 3, new.text, 'journal', 'J-' || new.id, new.role, new.ticket, new.at);
END;
CREATE TRIGGER search_journal_gone AFTER DELETE ON journal BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 3;
END;

CREATE TRIGGER search_lesson_added AFTER INSERT ON lessons BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 4, new.text, 'lesson', 'L-' || new.id, new.role, NULL, new.created_at);
END;
CREATE TRIGGER search_lesson_changed AFTER UPDATE OF text ON lessons BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 4;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 4, new.text, 'lesson', 'L-' || new.id, new.role, NULL, new.created_at);
END;
CREATE TRIGGER search_lesson_gone AFTER DELETE ON lessons BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 4;
END;

CREATE TRIGGER search_commitment_added AFTER INSERT ON commitments BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;
CREATE TRIGGER search_commitment_changed AFTER UPDATE OF text ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;
CREATE TRIGGER search_commitment_gone AFTER DELETE ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
END;

INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
SELECT id * 8 + 1, body, 'post', 'P-' || id, sender, ticket, at FROM posts;
INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
SELECT id * 8 + 2, text, 'decision',
       CASE WHEN ticket_id IS NULL THEN 'D-P' || topic || '-' || n
            ELSE 'D-' || ticket_id || '-' || n END,
       coalesce(decided_by, recorded_by), ticket_id, at
FROM decisions;
INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
SELECT id * 8 + 3, text, 'journal', 'J-' || id, role, ticket, at FROM journal;
INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
SELECT id * 8 + 4, text, 'lesson', 'L-' || id, role, NULL, created_at FROM lessons;
INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
SELECT id * 8 + 5, text, 'commitment', 'C-' || id, role, ticket, created_at FROM commitments;

-- Each `yard search`, `yard query` and `yard session show` a role ran, with
-- the rows it returned, for `yard activation cost` (section 9, lookups that
-- found nothing). `activation` is the run it came from, when it came from one.
CREATE TABLE lookups (
    id         INTEGER PRIMARY KEY,
    role       TEXT    NOT NULL,
    activation INTEGER REFERENCES activations (id),
    kind       TEXT    NOT NULL CHECK (kind IN ('search', 'query', 'session_show')),
    rows       INTEGER NOT NULL CHECK (rows >= 0),
    at         INTEGER NOT NULL
) STRICT;

CREATE INDEX lookups_role ON lookups (role, at);
