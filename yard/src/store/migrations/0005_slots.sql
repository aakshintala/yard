-- Caps per host. The lane cap and the build cap are separate. Slots in use are
-- counted from live claims and running jobs, never stored.
CREATE TABLE slots (
    host      TEXT    PRIMARY KEY,
    lane_cap  INTEGER NOT NULL CHECK (lane_cap >= 0),
    build_cap INTEGER NOT NULL CHECK (build_cap >= 0)
) STRICT, WITHOUT ROWID;
