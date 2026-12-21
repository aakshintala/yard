-- One activation host: yardd's local, owner-side runner, shared by all roles.
CREATE TABLE activation_host (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    host TEXT NOT NULL,
    failures INTEGER NOT NULL DEFAULT 0,
    held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1))
);
INSERT INTO activation_host (singleton, host) VALUES (1, 'control');
