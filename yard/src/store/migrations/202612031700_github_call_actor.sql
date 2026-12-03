-- The actor a call was made for: who asked `yard gh-token`. NULL for a
-- call the conductor made in a pass.
ALTER TABLE github_calls ADD COLUMN actor TEXT;
