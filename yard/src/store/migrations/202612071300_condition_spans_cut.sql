-- Where the daily delete of `condition_spans` last cut (docs/design/parks.md,
-- section 5; D-158-1): no wait time before it is counted. One row; the cut
-- only moves forward, as `held_from` does (worker.md, section 6b).
CREATE TABLE condition_spans_cut (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    cut_at INTEGER NOT NULL
) STRICT;
