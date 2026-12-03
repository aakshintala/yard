-- The owner's passkeys (docs/design/identities.md, section 4, and
-- docs/design/console-api.md, Passkey). Nothing here is a secret: public
-- keys, hashes and nonces that expire.

-- A registered passkey. `credential_id` is base64url. `passkey` is the
-- credential as the WebAuthn library serializes it (JSON): the COSE public
-- key, the signature counter and the backup flags. `sign_count` is the
-- highest signature counter an accepted assertion carried, 0 for an
-- authenticator that keeps none: the next one must be higher.
CREATE TABLE owner_credentials (
    id            INTEGER PRIMARY KEY,
    credential_id TEXT    NOT NULL UNIQUE,
    passkey       TEXT    NOT NULL CHECK (json_valid(passkey)),
    sign_count    INTEGER NOT NULL,
    label         TEXT    NOT NULL,
    created_at    INTEGER NOT NULL,
    last_used_at  INTEGER,
    revoked_at    INTEGER
) STRICT;

-- A one-time enrolment code, by its SHA-256 (hex). `state` is the library's
-- registration state once the browser has asked for its options.
CREATE TABLE owner_enrolments (
    code_hash  TEXT    PRIMARY KEY,
    label      TEXT    NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at    INTEGER,
    state      TEXT
) STRICT;

-- A challenge for one write. `action_hash` is the SHA-256 (hex) of the
-- request it was issued for; `state` is the library's authentication state.
-- A row is deleted when its assertion is accepted, or once expired.
CREATE TABLE webauthn_challenges (
    challenge   TEXT    PRIMARY KEY,
    action_hash TEXT    NOT NULL,
    state       TEXT    NOT NULL,
    expires_at  INTEGER NOT NULL
) STRICT;
