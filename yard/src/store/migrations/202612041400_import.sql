-- What `yard import github` records (move.md section 3). `imported_label`
-- is the process label the issue carried at import, for an export. A
-- decision imported from a ruling keeps the ruling's old id as `ref` and
-- the comment's URL as `url`; a ticket holds each `ref` once. `outside` is
-- set when the issue's author, or the author of a comment the import
-- carried, is not on the repo's `team_logins`: a host that takes only
-- marked tickets is never offered it (identities.md section 3). The plan
-- comment is a note, not a decision: it is not a ruling and no reader of
-- decisions sees it.
ALTER TABLE tickets ADD COLUMN imported_label TEXT;
ALTER TABLE tickets ADD COLUMN outside INTEGER NOT NULL DEFAULT 0;
ALTER TABLE decisions ADD COLUMN ref TEXT;
ALTER TABLE decisions ADD COLUMN url TEXT;
CREATE UNIQUE INDEX decisions_ticket_ref ON decisions (ticket_id, ref)
    WHERE ref IS NOT NULL;
CREATE TABLE ticket_notes (
    ticket_id INTEGER NOT NULL PRIMARY KEY REFERENCES tickets (id),
    text      TEXT    NOT NULL,
    author    TEXT    NOT NULL,
    url       TEXT    NOT NULL,
    at        INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
