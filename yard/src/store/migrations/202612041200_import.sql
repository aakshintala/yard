-- What `yard import github` records (move.md section 3). `imported_label`
-- is the process label the issue carried at import, for an export. A
-- decision imported from a ruling keeps the ruling's old id as `ref` and
-- the comment's URL as `url`; a ticket holds each `ref` once.
ALTER TABLE tickets ADD COLUMN imported_label TEXT;
ALTER TABLE decisions ADD COLUMN ref TEXT;
ALTER TABLE decisions ADD COLUMN url TEXT;
CREATE UNIQUE INDEX decisions_ticket_ref ON decisions (ticket_id, ref)
    WHERE ref IS NOT NULL;
