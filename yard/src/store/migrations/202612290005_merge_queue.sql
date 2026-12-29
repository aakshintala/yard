-- Merge visits survive a daemon restart; claim generations do not set order.
CREATE TABLE merge_queue (
    repo TEXT PRIMARY KEY,
    waiters TEXT NOT NULL CHECK (json_valid(waiters))
);
ALTER TABLE merge_locks ADD COLUMN visit_seq INTEGER NOT NULL DEFAULT 0;
