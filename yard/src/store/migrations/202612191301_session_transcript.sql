-- t-1088: the session-age rule (docs/design/pipeline.md, section 4) reads a
-- session's transcript size: the context its last turn read as the harness
-- reported it, or its runs' bytes over 4, marked an estimate. Its last turn's
-- time is `last_ended_at`, now kept for a lane's session too.
ALTER TABLE sessions ADD COLUMN transcript_tokens INTEGER;
ALTER TABLE sessions ADD COLUMN transcript_estimated INTEGER
    CHECK (transcript_estimated IN (0, 1));
