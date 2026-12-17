-- t-928: launching paused for one repo, as stored, so a restarted `yardd`
-- still holds it (`docs/design/settings.md`, "A pause for one repo"). One
-- row per paused repo, independent of the global `pause` row.
CREATE TABLE repo_pauses (
    repo      TEXT    PRIMARY KEY,
    paused_by TEXT    NOT NULL,
    reason    TEXT,
    since     INTEGER NOT NULL
) STRICT;
