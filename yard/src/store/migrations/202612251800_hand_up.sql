-- A run on a model picked by its wake hands to the normal model
-- (docs/design/roles.md section 10; D-1777-1 point 3, D-1777-2).
ALTER TABLE activations ADD COLUMN wake_model INTEGER NOT NULL DEFAULT 0 CHECK (wake_model IN (0, 1));
ALTER TABLE activations ADD COLUMN hand_up TEXT;
ALTER TABLE activations ADD COLUMN to_normal INTEGER NOT NULL DEFAULT 0 CHECK (to_normal IN (0, 1));
ALTER TABLE activations ADD COLUMN handed_from INTEGER REFERENCES activations(id);
ALTER TABLE sends ADD COLUMN hand_over INTEGER NOT NULL DEFAULT 0 CHECK (hand_over IN (0, 1));
