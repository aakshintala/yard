-- t-447: streams are no separate kind (console-api.md, The board,
-- "Channels"; Console 63). A channel may have a keeper and keyed threads;
-- `works.kind` goes, and a stream of old stays the same row with its keeper,
-- so each of its threads keeps its key. The kind column sits in a table
-- CHECK, which SQLite cannot drop: the table is rebuilt, keeping every row,
-- id and column but `kind`.
--
-- Tickets and posts refer to `works`: the checks on those references wait
-- for the commit, by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE works_aside AS SELECT * FROM works;

DROP TABLE works;

CREATE TABLE works (
    id        INTEGER PRIMARY KEY,
    slug      TEXT    NOT NULL UNIQUE,
    name      TEXT    NOT NULL,
    scope     TEXT    NOT NULL,
    opened_by TEXT    NOT NULL,
    keeper    TEXT,
    at        INTEGER NOT NULL,
    last_at   INTEGER NOT NULL,
    hidden    INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1))
) STRICT;

INSERT INTO works (id, slug, name, scope, opened_by, keeper, at, last_at, hidden)
SELECT id, slug, name, scope, opened_by, keeper, at, last_at, hidden FROM works_aside;

DROP TABLE works_aside;
