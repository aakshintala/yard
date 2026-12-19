-- t-1045: the channel's shelf (console-api.md, The channel's shelf,
-- Contract). One row per item on a channel's shelf: `work` is the channel's
-- slug, or null for General; `kind` is `file`, `ticket` or `link`; `ref` the
-- file id, the ticket id (`t-<n>`) or the URL; `topic` the root of the
-- thread it came from, or null. One row per `work` and `ref`, General's
-- included, so the unique index reads a null `work` as ''.

CREATE TABLE shelf_items (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    work      TEXT,
    kind      TEXT    NOT NULL CHECK (kind IN ('file', 'ticket', 'link')),
    ref       TEXT    NOT NULL,
    title     TEXT    NOT NULL,
    by        TEXT    NOT NULL,
    at        INTEGER NOT NULL,
    topic     INTEGER REFERENCES posts (id),
    pinned_by TEXT,
    pinned_at INTEGER,
    CHECK ((pinned_by IS NULL) = (pinned_at IS NULL))
) STRICT;

CREATE UNIQUE INDEX shelf_items_work_ref ON shelf_items (coalesce(work, ''), ref);
CREATE INDEX shelf_items_topic ON shelf_items (topic);
