-- The model a job ran on and that model's family, recorded when the job
-- starts. A review or verify is judged against the families recorded on the
-- ticket's build and fix jobs, the ones that wrote the change, not against
-- whatever the config says now. Empty for a check and for jobs from before.
ALTER TABLE jobs ADD COLUMN model TEXT;
ALTER TABLE jobs ADD COLUMN family TEXT;
