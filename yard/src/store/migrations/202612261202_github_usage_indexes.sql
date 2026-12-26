-- Bound status and alert reads to the recent routes and matching allowance windows.
CREATE INDEX github_calls_at ON github_calls(at);
CREATE INDEX github_calls_core_reset ON github_calls(app, rate_resource, installation_token, rate_reset);
CREATE INDEX github_calls_complete ON github_calls(app, id) WHERE rate_resource = 'core'
    AND installation_token = 1 AND remaining IS NOT NULL AND rate_limit IS NOT NULL
    AND rate_reset IS NOT NULL;
