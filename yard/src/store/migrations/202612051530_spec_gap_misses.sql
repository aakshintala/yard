-- `spec_gap` misses (`docs/design/review-rounds.md`, section 1f; ticket RR5).
-- A ruling on a `spec_gap` park writes one row per finding against the
-- question pass (`questions`) and the role that filed the ticket, or, with
-- `--not-a-gap`, against the review (`review`). Such a row names its ticket
-- and finding and no post, so `post_id` becomes nullable; a miss marked with
-- `yard miss` keeps its post and names no ticket, finding or `against`.
CREATE TABLE misses_new (
    id      INTEGER PRIMARY KEY,
    post_id INTEGER REFERENCES posts (id),
    kind    TEXT    NOT NULL CHECK (kind IN ('context', 'commitment', 'spec_gap')),
    by      TEXT    NOT NULL,
    why     TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    ticket  INTEGER REFERENCES tickets (id),
    finding INTEGER REFERENCES findings (id),
    against TEXT,
    CHECK ((kind = 'spec_gap') = (post_id IS NULL)),
    CHECK ((kind = 'spec_gap') = (ticket IS NOT NULL)),
    CHECK ((kind = 'spec_gap') = (finding IS NOT NULL)),
    CHECK ((kind = 'spec_gap') = (against IS NOT NULL))
) STRICT;
INSERT INTO misses_new (id, post_id, kind, by, why, at)
SELECT id, post_id, kind, by, why, at FROM misses;
DROP TABLE misses;
ALTER TABLE misses_new RENAME TO misses;
CREATE INDEX misses_ticket ON misses (ticket);
