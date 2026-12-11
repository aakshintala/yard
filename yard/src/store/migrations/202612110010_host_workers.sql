-- What each remote host's worker last sent of itself and when its connection
-- last went away, kept across a yardd restart (console-api.md, Amendment 23,
-- D-489-1): `worker` and `since` of a host not connected on `GET /api/system`.
CREATE TABLE host_workers (
    host    TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    threads INTEGER,
    down_at INTEGER
);
