-- The current hold's stable cause and when it was first observed.
-- Older holds begin timing when next observed.
ALTER TABLE activations ADD COLUMN held_since INTEGER;
ALTER TABLE activations ADD COLUMN held_cause TEXT;
ALTER TABLE activations ADD COLUMN held_check_version TEXT;
-- The last startup error belongs to the breaker, not an individual queued run.
ALTER TABLE activation_hosts ADD COLUMN held_since INTEGER;
ALTER TABLE activation_hosts ADD COLUMN last_error TEXT;
CREATE TABLE role_host_alert_notes (
    root INTEGER PRIMARY KEY,
    roles TEXT NOT NULL
);
