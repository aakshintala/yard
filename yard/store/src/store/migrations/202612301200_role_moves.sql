-- The host the config last gave a role. A default chosen with
-- `yard role host` stands until the config itself changes.
ALTER TABLE role_defaults ADD COLUMN configured TEXT;
UPDATE role_defaults SET configured = host;
-- A requested move holds its thread's queued starts until it ends.
CREATE TABLE role_moves (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    from_host TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_host TEXT NOT NULL,
    requested_by TEXT NOT NULL,
    requested_at INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'done', 'abandoned')),
    finished_at INTEGER,
    last_error TEXT
) STRICT;
CREATE UNIQUE INDEX role_moves_pending ON role_moves (role, subject)
    WHERE state = 'pending';
-- Running activations a move asked to stop. Such a stop leaves slot and edit
-- helpers alone; a later stop or restart by a person removes the row.
CREATE TABLE role_move_stops (
    activation INTEGER PRIMARY KEY REFERENCES activations (id) ON DELETE CASCADE
) STRICT;
-- Jobs written off with a lost machine: each is stopped, and what it
-- reported kept as history, once its runner answers again.
CREATE TABLE role_lost_jobs (
    key TEXT PRIMARY KEY,
    move INTEGER NOT NULL REFERENCES role_moves (id),
    activation INTEGER REFERENCES activations (id) ON DELETE CASCADE,
    reconciled_at INTEGER
) STRICT;
CREATE INDEX role_lost_jobs_open ON role_lost_jobs (key) WHERE reconciled_at IS NULL;
-- A finished move places again what has not started. A started one never moves.
DROP TRIGGER activation_placements_immutable;
CREATE TRIGGER activation_placements_immutable BEFORE UPDATE ON activation_placements
WHEN (SELECT state FROM activations WHERE id = OLD.activation) IS NOT 'queued'
    OR EXISTS (SELECT 1 FROM role_routes WHERE activation = OLD.activation)
BEGIN
    SELECT RAISE(ABORT, 'started placements are immutable');
END;
