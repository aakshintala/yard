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
-- Existing subjects remain on the local machine, even after config changes.
INSERT INTO role_placements (role, subject, host, generation)
SELECT DISTINCT role, 'topic:' || subject_id, (SELECT host FROM activation_host), 1
FROM activations WHERE subject_kind IN ('topic', 'post');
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
