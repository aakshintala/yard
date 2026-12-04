-- A reply that asks nothing (console-api.md, ticket 21): `yard post --quiet`
-- stores a reply addressed to `all` that makes no one owe and starts no
-- activation. Every post written before now is not quiet.
ALTER TABLE posts ADD COLUMN quiet INTEGER NOT NULL DEFAULT 0 CHECK (quiet IN (0, 1));
