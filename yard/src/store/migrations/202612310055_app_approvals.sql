-- Browser approval of an app (docs/design/identities.md section 4, "Approving
-- an app from the browser"). Hashes and names, not secrets.

-- A request an app started. Kept once approved or run out (`expires_at` past),
-- so that its challenge is never started again.
CREATE TABLE app_requests (
    challenge  TEXT    PRIMARY KEY,
    name       TEXT    NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

-- An approval whose one-time code the app has not yet collected.
CREATE TABLE app_approvals (
    code_hash     TEXT    PRIMARY KEY,
    challenge     TEXT    NOT NULL,
    -- `owner_credentials.id` of the passkey that approved.
    credential_id INTEGER NOT NULL,
    name          TEXT    NOT NULL,
    expires_at    INTEGER NOT NULL
) STRICT;
