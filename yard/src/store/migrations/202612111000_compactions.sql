-- Compactions (`docs/design/roles.md`, section 10; ticket R16).
--
-- One row per compaction `yard activation restore` put state back after:
-- the session and activation it happened in, when, and the context size in
-- tokens before and after, from the hook's input (NULL when it gave none).
-- `mark` is the harness's own id for the compaction when the hook's input
-- leads to one, so a hook that runs twice for one compaction counts it once.
CREATE TABLE compactions (
    id            INTEGER PRIMARY KEY,
    session_id    INTEGER REFERENCES sessions (id),
    activation    INTEGER NOT NULL REFERENCES activations (id),
    at            INTEGER NOT NULL,
    tokens_before INTEGER,
    tokens_after  INTEGER,
    mark          TEXT,
    UNIQUE (activation, mark)
) STRICT;
CREATE INDEX compactions_session ON compactions (session_id, at);

-- A new end reason, `compacted`: the harness compacted the activation's
-- session and `restore` did not record it (section 10; D-207-1). The CHECK
-- is widened in place: rebuilding `activations` would set aside every row
-- of the many tables that reference it, and a wider list of allowed values
-- changes nothing stored. RESET reloads this connection's schema; the
-- CREATE TABLE above has already changed the schema cookie for others.
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
SET sql = replace(sql, '''timeout'', ''failed'', ''stopped'')',
                       '''timeout'', ''failed'', ''stopped'', ''compacted'')')
WHERE type = 'table' AND name = 'activations';
PRAGMA writable_schema = RESET;

-- The context in tokens the activation's newest turn read, when its job
-- reported one: with `compaction_hooks = false` a session past half its
-- window is not resumed (section 10).
ALTER TABLE activations ADD COLUMN last_context INTEGER;
