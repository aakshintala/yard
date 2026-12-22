-- Kept helper jobs (docs/design/roles.md, "An activation delegates"): `keep`
-- marks a helper that goes on running when its activation ends. The
-- commitment on such a job holds the subject its end starts the role on again;
-- `held_until` keeps that from firing while an activation of the role is
-- reading or stopping the job. The three are null on every other commitment.
ALTER TABLE jobs ADD COLUMN keep INTEGER NOT NULL DEFAULT 0 CHECK (keep IN (0, 1));
ALTER TABLE commitments ADD COLUMN subject_kind TEXT;
ALTER TABLE commitments ADD COLUMN subject_id TEXT;
ALTER TABLE commitments ADD COLUMN held_until INTEGER;
