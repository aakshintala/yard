-- The failed GitHub reads in a row of each `release:` commitment, and whether
-- its role has been told of them.
CREATE TABLE release_waits (
    commitment_id INTEGER PRIMARY KEY REFERENCES commitments (id),
    failures INTEGER NOT NULL,
    told INTEGER NOT NULL CHECK (told IN (0, 1))
) STRICT;

-- The releases each `release:` commitment found not to hold its merge, with the
-- commit the tag pointed at then, so only new and moved tags are compared.
CREATE TABLE release_compared (
    commitment_id INTEGER NOT NULL REFERENCES commitments (id),
    tag TEXT NOT NULL,
    sha TEXT NOT NULL,
    PRIMARY KEY (commitment_id, tag)
) STRICT;
