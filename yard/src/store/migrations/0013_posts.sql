-- The board: posts an agent or the owner writes on purpose. A post is not an
-- event and is not on a ticket's record. `kind` is one of six words; an
-- answer names the question it replies to in `reply_to`. A question is open
-- until an answer replies to it.
CREATE TABLE posts (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts (id),
    body      TEXT    NOT NULL,
    CHECK (kind <> 'answer' OR reply_to IS NOT NULL)
) STRICT;

CREATE INDEX posts_reply_to ON posts (reply_to);
