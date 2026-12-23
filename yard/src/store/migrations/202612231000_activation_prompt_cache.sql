-- The prompt cache lifetime an activation ran with, `5m` or `1h`, from its
-- role's `prompt_cache` (docs/design/roles.md, section 1). Set on a Claude
-- Code activation, `1h` when the role sets none; NULL on any other harness,
-- and on rows from before this migration.
ALTER TABLE activations ADD COLUMN prompt_cache TEXT CHECK (prompt_cache IS NULL OR prompt_cache IN ('5m', '1h'));
