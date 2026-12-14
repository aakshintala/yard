-- Summarise (`docs/design/console-api.md`; t-535): a summary job whose
-- launch errored is stopped, since the worker may have started it and only
-- its reply was lost. `stopping` holds that launch error while the stop is
-- not yet confirmed: the job stays `running`, so the topic's one-job fence
-- holds, and `yardd` retries the stop each tick. NULL for every other job.
ALTER TABLE summary_jobs ADD COLUMN stopping TEXT;
