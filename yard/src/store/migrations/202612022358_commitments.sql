-- Commitments: "when <trigger> then <text>", owned by a role. yardd fires an
-- open commitment once, in the store call that writes what its trigger
-- names, and posts a `due` post from `yardd` to the role. `trigger` is the
-- trigger in its stored form; `ticket` the ticket it names; `fire_at` (ms) is
-- for time triggers. A fired commitment stays `fired` until the role marks
-- it `done` or `dropped`.
--
-- The new post kind `due` needs the `posts` kind CHECK rebuilt, as in
-- 202612022136_board_topics.
CREATE TABLE posts_new (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed', 'due')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts_new (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES posts_new (id),
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK ((kind IN ('answer', 'reply', 'closed')) = (topic IS NOT NULL))
) STRICT;
INSERT INTO posts_new (id, at, sender, addressee, kind, ticket, reply_to, body, topic)
SELECT id, at, sender, addressee, kind, ticket, reply_to, body, topic
FROM posts;
DROP TABLE posts;
ALTER TABLE posts_new RENAME TO posts;
CREATE INDEX posts_reply_to ON posts (reply_to);
CREATE INDEX posts_topic ON posts (topic);

CREATE TABLE commitments (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    trigger     TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    fire_at     INTEGER,
    text        TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    state       TEXT    NOT NULL CHECK (state IN ('open', 'fired', 'done', 'dropped')),
    created_at  INTEGER NOT NULL,
    created_by  TEXT    NOT NULL,
    activation  INTEGER,
    fired_at    INTEGER,
    fired_post  INTEGER REFERENCES posts (id),
    closed_at   INTEGER,
    closed_by   TEXT,
    closed_text TEXT
) STRICT;

CREATE INDEX commitments_ticket ON commitments (ticket, state);
CREATE INDEX commitments_role ON commitments (role, state);
