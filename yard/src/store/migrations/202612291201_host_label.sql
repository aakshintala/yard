-- t-2903: what a `host:<name>` label needs to mark its ticket
-- (docs/design/identities.md section 3): who set each such label (`by_whom`,
-- JSON from label to setter), the labels a mark was already set or cleared
-- over (`done`), and why one did not mark (`why`).
CREATE TABLE host_labels (
    ticket  INTEGER PRIMARY KEY,
    by_whom TEXT NOT NULL DEFAULT '{}',
    done    TEXT,
    why     TEXT
) STRICT;
