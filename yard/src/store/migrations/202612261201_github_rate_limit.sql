-- GitHub's response headers for the allowance and its window.
ALTER TABLE github_calls ADD COLUMN rate_limit INTEGER;
ALTER TABLE github_calls ADD COLUMN rate_reset INTEGER;
ALTER TABLE github_calls ADD COLUMN rate_resource TEXT;
ALTER TABLE github_calls ADD COLUMN installation_token INTEGER;
