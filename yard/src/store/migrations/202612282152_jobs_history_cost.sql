-- Keep dispatcher work proportional to the jobs each query can return.
CREATE INDEX jobs_ended_at ON jobs (ended_at) WHERE ended_at IS NOT NULL;

CREATE INDEX jobs_unremoved_slots ON jobs (id)
    WHERE slot_repo IS NOT NULL AND slot_host IS NOT NULL
      AND state IS NOT NULL AND slot_removed_at IS NULL;

CREATE INDEX jobs_live ON jobs (kind, id) WHERE state IS NULL;

-- Keep malformed results in the candidate set: the claim still reports them
-- as an error, while building the index never evaluates invalid JSON.
CREATE INDEX jobs_unremoved_edits ON jobs (id)
    WHERE edit IS NOT NULL AND edit_result IS NOT NULL
      AND CASE WHEN json_valid(edit_result)
               THEN json_extract(edit_result, '$.unremoved') = 1 ELSE 1 END;

CREATE INDEX jobs_model_run ON jobs (run_id) WHERE kind != 'check';
