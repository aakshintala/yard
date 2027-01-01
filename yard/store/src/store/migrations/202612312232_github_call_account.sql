-- Calls recorded before account attribution remain unknown.
ALTER TABLE github_calls ADD COLUMN account TEXT;
