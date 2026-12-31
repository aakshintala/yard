-- What the service charged for a start when this `make` or `start` was sent,
-- in dollars; NULL for one sent before this was kept, and for other calls.
ALTER TABLE machine_ops ADD COLUMN start_charge REAL;
