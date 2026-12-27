-- Keep dispatcher work proportional to the jobs each query can return.
CREATE INDEX jobs_ended_at ON jobs (ended_at) WHERE ended_at IS NOT NULL;

CREATE INDEX jobs_unremoved_slots ON jobs (id)
    WHERE slot_repo IS NOT NULL AND slot_host IS NOT NULL
      AND state IS NOT NULL AND slot_removed_at IS NULL;

CREATE INDEX jobs_live ON jobs (id) WHERE state IS NULL;

CREATE INDEX jobs_unremoved_edits ON jobs (id)
    WHERE edit IS NOT NULL AND edit_result IS NOT NULL
      AND json_extract(edit_result, '$.unremoved') = 1;

CREATE INDEX jobs_model_run ON jobs (run_id) WHERE kind != 'check';
