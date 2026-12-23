-- 1 on a reviewer or verify job that lost Fiber's hub: `yard job end` refuses
-- a verdict its session gives from then on (docs/design/parks.md section 1,
-- t-1537). Kept on the job, so a yardd that restarts before the job's end is
-- recorded refuses it too.
ALTER TABLE jobs ADD COLUMN verdict_closed INTEGER NOT NULL DEFAULT 0;
