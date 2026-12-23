-- The display name a role set with `yard role name`: what the owner sees
-- in place of its id (docs/design/console-api.md, "Display names").
CREATE TABLE role_names (
    role TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    at INTEGER NOT NULL
);
