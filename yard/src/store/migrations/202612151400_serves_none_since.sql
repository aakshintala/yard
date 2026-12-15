-- parks.md section 1 (D-820-1, t-820): since when a connected host with a
-- free lane has served none of the repos with ready tickets, kept so a
-- restart of yardd does not restart the 10 minutes.
CREATE TABLE host_serves_none_since (
    host  TEXT    PRIMARY KEY,
    since INTEGER NOT NULL
) STRICT;
