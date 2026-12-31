-- The part of yard that read one pull request (t-2742); NULL for every other
-- request.
ALTER TABLE github_calls ADD COLUMN caller TEXT;
