-- Repeating commitments (`docs/design/roles.md`, section 2a; ticket R9).
-- `repeat` is 1 for a commitment added with `--repeat`: it fires on every
-- match and stays `open` until the role drops it. `fires` counts its fires;
-- a one-shot commitment that fired before this migration counts 1. For an
-- `every:` trigger, `fire_at` is its next fire, moved on in the transaction
-- that fires it, so a restart of `yardd` neither loses nor repeats one.
ALTER TABLE commitments ADD COLUMN repeat INTEGER NOT NULL DEFAULT 0 CHECK (repeat IN (0, 1));
ALTER TABLE commitments ADD COLUMN fires INTEGER NOT NULL DEFAULT 0 CHECK (fires >= 0);
UPDATE commitments SET fires = 1 WHERE fired_at IS NOT NULL;
