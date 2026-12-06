-- The owner's last look at each thread, and the marks roles picked
-- (docs/design/console-api.md, Amendment 2026-12-05 (5), ticket 29).
--
-- `reads`: per topic, the newest post id the owner has seen in it and when.
-- The value only moves forward. A topic with no row is unread. Every topic
-- that exists now is seeded at its newest post, so nothing turns unread at
-- the deploy.
CREATE TABLE reads (
    topic INTEGER PRIMARY KEY REFERENCES posts (id),
    post  INTEGER NOT NULL,
    at    INTEGER NOT NULL
) STRICT;

INSERT INTO reads (topic, post, at)
SELECT m.topic, MAX(p.id), MAX(p.at)
FROM (SELECT DISTINCT topic FROM topic_members) m
JOIN posts p ON p.id = m.topic OR p.topic = m.topic
GROUP BY m.topic;

-- `role_marks`: the glyph and colour a role picked. A role with no row has
-- the mark derived from its name. No two rows hold the same pair.
CREATE TABLE role_marks (
    role   TEXT    PRIMARY KEY,
    glyph  TEXT    NOT NULL,
    colour TEXT    NOT NULL,
    at     INTEGER NOT NULL,
    UNIQUE (glyph, colour)
) STRICT;
