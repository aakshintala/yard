-- The standing reports roles write, a row a write; a read takes a repo's
-- newest (console-api.md, "Standing reports").
CREATE TABLE reports (
    repo TEXT NOT NULL,
    "by" TEXT NOT NULL,
    at INTEGER NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX reports_repo ON reports (repo, at);
