-- A rotate's new token names the token it replaces. The old token stays live
-- until the new one is first used, so a rotate whose reply is lost leaves the
-- caller its old token.
ALTER TABLE tokens ADD COLUMN replaces INTEGER REFERENCES tokens (id);
