-- The failed GitHub reads in a row of each `release:` commitment, and whether
-- its role has been told of them.
CREATE TABLE release_waits (
    commitment_id INTEGER PRIMARY KEY REFERENCES commitments (id),
    failures INTEGER NOT NULL,
    told INTEGER NOT NULL CHECK (told IN (0, 1))
) STRICT;
