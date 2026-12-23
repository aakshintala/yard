-- The ids of the app's reports already posted, so that a second send of one
-- makes no second post (console-api.md, "The app's reports").
CREATE TABLE app_reports (
    id TEXT PRIMARY KEY,
    post INTEGER NOT NULL
);
CREATE INDEX app_reports_post ON app_reports (post);
