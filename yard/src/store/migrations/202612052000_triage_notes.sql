-- Triage of the owner's new threads (console-api.md, ticket 16; D-125-1).
-- A note the owner started from `POST /api/topics` with no role named goes
-- to the triage role, and only such a note is triaged: a Direct note to the
-- same role is not. `yardd` records that origin here, in the note's
-- transaction.
CREATE TABLE triage_notes (
    post INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;
