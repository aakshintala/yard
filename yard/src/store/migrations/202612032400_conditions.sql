-- Wait conditions the owner hears of (docs/design/console-api.md, the
-- Activity row; parks.md section 1). One row per condition, not per ticket:
-- when it opened, and the alert post once one is written. Each ticket that
-- waits on it is a holder; the last one to release closes the condition.
CREATE TABLE conditions (
    key       TEXT    PRIMARY KEY,
    opened_at INTEGER NOT NULL,
    alert     INTEGER
) STRICT;

CREATE TABLE condition_holders (
    key    TEXT    NOT NULL REFERENCES conditions (key),
    ticket INTEGER NOT NULL,
    PRIMARY KEY (key, ticket)
) STRICT;
