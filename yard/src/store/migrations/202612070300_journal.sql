-- The journal (`docs/design/roles.md`, section 10; ticket R14): short lines
-- a role's session writes as it goes, for the role's other sessions and its
-- own later self. A line wakes nobody and is not a post.
--
-- `session_id` is the session the line was written on, by the table of
-- section 10: `ticket:<id>` for any subject with a ticket, `topic:<root>`
-- for a topic with none, `post:<id>` for a post with neither, and
-- `activation:<id>` for one that is its own session (a fire with no ticket,
-- an improve run). `closed_by` is the line that closed this one, set in the
-- transaction that writes it (D-205-1); NULL while the line is open.
CREATE TABLE journal (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    activation  INTEGER NOT NULL REFERENCES activations (id),
    session_id  TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    topic       INTEGER REFERENCES posts (id),
    text        TEXT    NOT NULL,
    at          INTEGER NOT NULL,
    closed_by   INTEGER REFERENCES journal (id)
) STRICT;

CREATE INDEX journal_role ON journal (role, id);
CREATE INDEX journal_session ON journal (role, session_id, id);
CREATE INDEX journal_activation ON journal (activation);
