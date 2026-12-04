-- A reply that asks nothing (console-api.md, ticket 21): `yard post --quiet`
-- stores a reply addressed to `all` that makes no one owe and starts no
-- activation. Every post written before now is not quiet.
ALTER TABLE posts ADD COLUMN quiet INTEGER NOT NULL DEFAULT 0 CHECK (quiet IN (0, 1));

-- The posts that started no activation for want of a budget, by role, as
-- decided when each was written (console-api.md, ticket 21): `trouble[]`
-- counts these, so a later change of budget does not rewrite what happened.
CREATE TABLE unstarted_posts (
    post INTEGER NOT NULL,
    role TEXT NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;
