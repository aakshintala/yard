-- Find relevant events, costless model jobs and thread activations.
CREATE INDEX events_name_at ON events (name, at);
CREATE INDEX jobs_costless_model ON jobs (kind, run_id)
    WHERE kind != 'check' AND cost_usd IS NULL;
CREATE INDEX activations_subject_lookup ON activations (subject_kind, subject_id);
CREATE INDEX tickets_activation ON tickets (activation);
