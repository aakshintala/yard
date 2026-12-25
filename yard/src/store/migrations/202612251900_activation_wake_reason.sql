-- The wake of this run, independent of the model and cache settings.
-- Older activations remain NULL and report as unknown.
ALTER TABLE activations ADD COLUMN wake_reason TEXT;
