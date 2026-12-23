-- Whether the sender of a file gave it no name, such as a pasted image
-- (app.md, Encrypted notifications; D-1505-1).
ALTER TABLE files ADD COLUMN unnamed INTEGER NOT NULL DEFAULT 0;
