-- t-1221: the host a job was started on, which is not always its run's: a
-- host check keeps its lane's run and runs on the check's host. A merge or
-- close stops a job there, and frees its slot there. NULL for a job from
-- before this, whose host is its run's.
ALTER TABLE jobs ADD COLUMN host TEXT;
