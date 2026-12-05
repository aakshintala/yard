-- Check receipts (`docs/design/pipeline.md`, section 5; ticket P6). A passed
-- local check that left the worktree clean writes one; a later check of the
-- same tree, command and tools on the same host, within the repo's
-- `receipt_days`, is done without a run.
CREATE TABLE check_receipts (
    id           INTEGER PRIMARY KEY,
    repo         TEXT    NOT NULL,
    tree         TEXT    NOT NULL,
    command_hash TEXT    NOT NULL,
    tools        TEXT    NOT NULL,
    host         TEXT    NOT NULL,
    job          INTEGER NOT NULL REFERENCES jobs (id),
    at           INTEGER NOT NULL
) STRICT;
CREATE INDEX check_receipts_key ON check_receipts (repo, tree, command_hash, host);
CREATE INDEX check_receipts_job ON check_receipts (job);
