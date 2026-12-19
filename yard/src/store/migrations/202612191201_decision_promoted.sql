-- t-1081: a decision posted minor that a ratification made major (D-1081-1)
-- stood from its posting, so it keeps its posting time as the time it came
-- into force, not the ratification's. `promoted` marks it.
ALTER TABLE posts ADD COLUMN promoted INTEGER NOT NULL DEFAULT 0 CHECK (promoted IN (0, 1));
