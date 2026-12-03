-- The highest signature counter an accepted assertion of a passkey carried,
-- 0 for an authenticator that keeps none: the next assertion must carry a
-- higher one. A passkey stored before this column starts at the counter its
-- serialized credential holds.
ALTER TABLE owner_credentials ADD COLUMN sign_count INTEGER NOT NULL DEFAULT 0;

UPDATE owner_credentials
SET sign_count = COALESCE(json_extract(passkey, '$.cred.counter'), 0);
