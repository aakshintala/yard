-- What the wait pass last saw of a ticket's head checks (pipeline.md section
-- 8, `stall:<ticket>`): `running_at` is the last read that showed one
-- running, and `still_running` is whether the newest read still did.
CREATE TABLE check_sightings (
    ticket INTEGER PRIMARY KEY,
    running_at INTEGER NOT NULL,
    still_running INTEGER NOT NULL CHECK (still_running IN (0, 1))
) STRICT;
