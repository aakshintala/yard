-- The commit a check job was started on. A check left behind by a crash is
-- adopted only when this is the commit the conductor now checks; otherwise its
-- result is discarded and a fresh check runs. Empty for other jobs and for
-- jobs from before.
ALTER TABLE jobs ADD COLUMN commit_sha TEXT;
