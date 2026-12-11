-- A permission prompt put to the owner (docs/design/harness.md, Amendment
-- 2026-12-05, ticket H12).
--
-- A new post kind `permission`. The kind CHECK only widens, so it is edited
-- in place, SQLite's documented way to loosen a CHECK: rebuilding `posts`
-- would mean setting aside every row of the many tables that reference it.
-- RESET reloads the schema on this connection, so the new CHECK holds at once.
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
SET sql = replace(sql, '''event'', ''action'')', '''event'', ''action'', ''permission'')')
WHERE type = 'table' AND name = 'posts';
PRAGMA writable_schema = RESET;

-- One request a role's session made for a tool call. `input` is as shown to
-- the owner, after secret removal; `removed` counts the values taken out.
-- `state` is `waiting` until the owner answers (`allowed`, `denied`) or it
-- can no longer be answered (`expired`, with `why`).
CREATE TABLE permission_requests (
    id          INTEGER PRIMARY KEY,
    activation  INTEGER NOT NULL REFERENCES activations (id),
    role        TEXT    NOT NULL,
    tool        TEXT    NOT NULL,
    input       TEXT    NOT NULL,
    removed     INTEGER NOT NULL DEFAULT 0,
    reason      TEXT    NOT NULL DEFAULT '',
    session     TEXT,
    post        INTEGER REFERENCES posts (id),
    asked_at    INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    state       TEXT    NOT NULL DEFAULT 'waiting'
                CHECK (state IN ('waiting', 'allowed', 'denied', 'expired')),
    note        TEXT,
    why         TEXT    CHECK (why IN ('timeout', 'session_ended', 'worker_gone', 'restart')),
    answered_at INTEGER,
    CHECK ((state = 'expired') = (why IS NOT NULL))
) STRICT;

CREATE INDEX permission_requests_waiting ON permission_requests (state, activation);

-- Requests refused at once because too many were waiting for the owner.
ALTER TABLE activations ADD COLUMN permissions_refused INTEGER NOT NULL DEFAULT 0;
