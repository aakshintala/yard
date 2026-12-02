-- Tokens: the credentials roles and workers present on the socket. The store
-- keeps SHA-256 of a token (hex), never the token. `scope` is a JSON object:
-- `{"review": true}` for the review worker, `{}` otherwise. `bind_uid` is the
-- Unix uid a token is accepted from; NULL accepts any. `ticket_id` and
-- `claim_gen` are for lane tokens. Times are Unix ms; `expires_at` NULL never
-- expires by time.
CREATE TABLE tokens (
    id             INTEGER PRIMARY KEY,
    identity       TEXT    NOT NULL,
    hash           TEXT    NOT NULL UNIQUE,
    scope          TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(scope)),
    bind_uid       INTEGER,
    ticket_id      INTEGER REFERENCES tickets (id),
    claim_gen      INTEGER,
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER,
    revoked_at     INTEGER,
    revoked_by     TEXT,
    last_used_at   INTEGER,
    last_used_from TEXT
) STRICT;

CREATE INDEX tokens_identity ON tokens (identity);

-- Store-wide actions with no ticket: token issue, revoke and rotate. Append-only.
CREATE TABLE audit (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    actor   TEXT    NOT NULL,
    action  TEXT    NOT NULL,
    subject TEXT    NOT NULL,
    at      INTEGER NOT NULL
) STRICT;

CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;

CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;

-- Store-wide counters. `claim_gen` numbers claims: each claim takes the next
-- value in its own transaction, so no two claims ever share one, even when a
-- claim is released and retaken in the same millisecond.
CREATE TABLE counters (
    name  TEXT    PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

INSERT INTO counters (name, value) VALUES ('claim_gen', 0);

-- Claims from before this migration have generation 0.
ALTER TABLE claims ADD COLUMN gen INTEGER NOT NULL DEFAULT 0;
