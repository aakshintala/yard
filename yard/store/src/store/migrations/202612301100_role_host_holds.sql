-- Keep the legacy row as the local host label; startup failures belong to
-- the execution host, not every machine that can run a role.
CREATE TABLE activation_hosts (
    host TEXT PRIMARY KEY,
    failures INTEGER NOT NULL DEFAULT 0,
    held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1))
);
INSERT INTO activation_hosts (host, failures, held)
SELECT host, failures, held FROM activation_host;
