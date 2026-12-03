-- Console sign-in and the two write tiers (docs/design/identities.md,
-- section 4). Nothing here is a secret: hashes and labels.

-- A signed-in browser. `hash` is the SHA-256 (hex) of the session cookie;
-- `credential` is the passkey that signed in. A session ends at
-- `expires_at`, at logout, or when its passkey is revoked.
CREATE TABLE console_sessions (
    hash       TEXT    PRIMARY KEY,
    credential INTEGER NOT NULL REFERENCES owner_credentials (id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

-- The session a write's challenge was issued to; NULL for a sign-in.
ALTER TABLE webauthn_challenges ADD COLUMN session_hash TEXT;

-- Each owner post the console wrote: the label of the passkey behind it, and
-- whether a fresh assertion signed it (1) or the session alone made it (0).
-- An owner answer approves a keep-list item only when `signed` is 1.
CREATE TABLE owner_writes (
    post    INTEGER PRIMARY KEY REFERENCES posts (id),
    passkey TEXT    NOT NULL,
    signed  INTEGER NOT NULL CHECK (signed IN (0, 1))
) STRICT;
