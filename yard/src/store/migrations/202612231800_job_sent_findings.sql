-- The findings a verify job was started with, as a JSON array of their ids
-- (t-1529). The job's form is read against these, not the findings open when
-- it ends: one settled while it runs was still sent. NULL on every other job
-- and on a verify started before the column.
ALTER TABLE jobs ADD COLUMN sent_findings TEXT;
