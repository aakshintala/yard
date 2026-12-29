CREATE TABLE role_defaults (
    role TEXT PRIMARY KEY,
    host TEXT NOT NULL
) STRICT;
CREATE TABLE role_placements (
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    PRIMARY KEY (role, subject)
) STRICT;
CREATE TABLE activation_placements (
    activation INTEGER PRIMARY KEY REFERENCES activations(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0)
) STRICT;
-- Resolve historical post activations to their thread root, just as new work
-- does. Non-thread posts and absent subjects have no saved thread placement.
INSERT INTO role_placements (role, subject, host, generation)
SELECT DISTINCT a.role, 'topic:' || COALESCE(p.topic, p.id),
       (SELECT host FROM activation_host), 1
FROM activations a
JOIN posts p ON p.id = CAST(a.subject_id AS INTEGER)
WHERE a.subject_kind IN ('topic', 'post')
  AND (p.topic IS NOT NULL OR p.kind = 'question'
       OR EXISTS (SELECT 1 FROM topic_roots WHERE root = p.id));
INSERT INTO activation_placements (activation, host, generation)
SELECT id, (SELECT host FROM activation_host), 1 FROM activations;
CREATE TABLE role_routes (
    activation INTEGER PRIMARY KEY REFERENCES activations(id) ON DELETE CASCADE,
    key TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL,
    account TEXT,
    runner TEXT,
    mapping_revision TEXT NOT NULL
) STRICT;
CREATE TRIGGER role_routes_immutable BEFORE UPDATE ON role_routes BEGIN
    SELECT RAISE(ABORT, 'role job routes are immutable');
END;
CREATE TRIGGER activation_placements_immutable BEFORE UPDATE ON activation_placements BEGIN
    SELECT RAISE(ABORT, 'queued placements are immutable');
END;
