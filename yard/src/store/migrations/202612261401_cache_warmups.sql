-- t-2267: each request `yardd` sent to keep a role's fixed part in the
-- prompt cache (docs/design/roles.md section 1). No activation: nothing that
-- counts sessions or activations reads it. `handle` is NULL until the job
-- started; `failed` marks a request that was dropped.
CREATE TABLE cache_warmups (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    model TEXT NOT NULL,
    handle TEXT,
    sent_at INTEGER NOT NULL,
    ended_at INTEGER,
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1)),
    cost_usd REAL,
    cache_read INTEGER,
    cache_write INTEGER
) STRICT;
CREATE INDEX cache_warmups_pair ON cache_warmups (role, model, sent_at);
