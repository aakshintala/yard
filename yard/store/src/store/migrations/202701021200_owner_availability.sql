-- The owner's availability is independent of operating settings.
CREATE TABLE owner_availability (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    available INTEGER NOT NULL CHECK (available IN (0, 1)),
    changed_at INTEGER,
    last_heard_at INTEGER
);

-- Existing owner messages count as the last time the owner was heard too.
INSERT INTO owner_availability (id, available, changed_at, last_heard_at)
SELECT 1, 1, NULL, MAX(at) FROM posts
WHERE sender = 'owner' AND kind IN ('post', 'question', 'answer')
HAVING MAX(at) IS NOT NULL;
