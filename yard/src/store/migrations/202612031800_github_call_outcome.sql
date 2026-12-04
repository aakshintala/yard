-- How a `yard gh-token` request ended: `granted`, `refused`, `unconfigured`
-- or `github_error`. Each request writes one row with this set, its method
-- `gh-token` and its route the repo asked for. NULL on a row for one HTTP
-- request.
ALTER TABLE github_calls ADD COLUMN outcome TEXT;
