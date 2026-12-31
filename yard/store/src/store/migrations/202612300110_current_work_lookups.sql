-- State and subject lookups do not walk unrelated retained activation or
-- decision history (t-2977).
CREATE INDEX activations_running ON activations (id) WHERE state = 'running';
CREATE INDEX decisions_subject_number ON decisions (ticket_id, topic, n);
CREATE INDEX decisions_any_topic ON decisions (topic, n);
