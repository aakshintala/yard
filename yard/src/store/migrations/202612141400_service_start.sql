-- console-api.md, Alerts a role acts on (t-793): when `yardd` last started.
-- For `[alerts] present_minutes` after it every role counts as present, read
-- by each of `yardd`'s store connections; `judged` is set once the alerts
-- raised inside that window have been judged for a role that is not there.
CREATE TABLE service_start (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    at     INTEGER NOT NULL,
    judged INTEGER NOT NULL DEFAULT 0 CHECK (judged IN (0, 1))
) STRICT;
