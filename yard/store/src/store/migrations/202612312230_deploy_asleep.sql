-- The hosts of `without` a deploy left out because their rented machine slept.
ALTER TABLE deploys ADD COLUMN asleep TEXT NOT NULL DEFAULT '[]';
