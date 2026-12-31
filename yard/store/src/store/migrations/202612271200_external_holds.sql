-- Holds on another repo's GitHub issue or pull request (move.md, section 3).
-- `state` and `checked_at` are the last read that worked; `comment_at` and
-- `comment_url` the newest comment when the hold was set, NULL with none.
CREATE TABLE external_holds (
    ticket_id   INTEGER NOT NULL REFERENCES tickets (id),
    repo        TEXT    NOT NULL COLLATE NOCASE,
    number      INTEGER NOT NULL CHECK (number > 0),
    url         TEXT    NOT NULL,
    state       TEXT    NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
    checked_at  INTEGER NOT NULL,
    comment_at  INTEGER,
    comment_url TEXT,
    set_at      INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, repo, number),
    CHECK ((comment_at IS NULL) = (comment_url IS NULL))
) STRICT, WITHOUT ROWID;
