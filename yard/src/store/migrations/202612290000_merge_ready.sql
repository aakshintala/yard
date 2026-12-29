-- t-2825: since when each repo has had a ticket ready to merge, for the
-- watch's merge stall (docs/design/pipeline.md, "The watch"). A row goes when
-- the repo has nothing ready or is paused.
CREATE TABLE merge_ready (
    repo  TEXT PRIMARY KEY,
    since INTEGER NOT NULL
) STRICT;
