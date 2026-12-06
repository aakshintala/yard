-- Pause outlives a restart (`docs/design/settings.md`, ticket 4). One row
-- while launching is paused: who paused, why and since when. `yard resume`
-- deletes it; `yardd` reads it at start.
CREATE TABLE pause (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    paused_by TEXT NOT NULL,
    reason TEXT,
    since INTEGER NOT NULL
);
