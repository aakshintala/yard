-- Usage per activation and the cost table (`docs/design/roles.md`, section
-- 6; ticket R6, D-170-1 and P-467).
--
-- `activations.cost_usd` is the cost the job's record gives, NULL when it
-- gives none. `cost_per_session` is 1 when that figure is cumulative over
-- the harness session (a resumed Claude Code job reports the session's
-- total), 0 when it is the run's own, NULL when the record does not say:
-- `yard activation cost` sums one figure per session, never a resumed
-- session's earlier runs again.
ALTER TABLE activations ADD COLUMN cost_usd REAL;
ALTER TABLE activations ADD COLUMN cost_per_session INTEGER CHECK (cost_per_session IN (0, 1));

-- The activation whose token wrote the post, stamped from the token's
-- `activation_id`; NULL for every other writer (D-170-1, 1).
ALTER TABLE posts ADD COLUMN activation INTEGER REFERENCES activations (id);
CREATE INDEX posts_activation ON posts (activation) WHERE activation IS NOT NULL;

-- A long session's cost for the day, as its transcript reports it; NULL when
-- it was not recorded.
ALTER TABLE session_days ADD COLUMN cost_usd REAL CHECK (cost_usd >= 0);
