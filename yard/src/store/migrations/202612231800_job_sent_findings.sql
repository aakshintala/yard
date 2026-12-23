-- The findings a verify job was started with, as a JSON array of their ids
-- (t-1529). The job's form is read against these, not the findings open when
-- it ends: one settled while it runs was still sent. NULL on every other job
-- and on a verify that ended before the column.
ALTER TABLE jobs ADD COLUMN sent_findings TEXT;

-- A verify in flight now has no such record: rebuild it for each ticket's
-- newest verify, unless its verdict is recorded. Its findings are those open
-- now and those settled since its brief was built. One whose form is already
-- recorded had it checked against the findings open at that moment, so for it
-- they are those open now and those settled since the form.
UPDATE jobs SET sent_findings = (
    SELECT json_group_array(id) FROM (
        SELECT findings.id
        FROM findings JOIN reviews ON reviews.id = findings.review_id
        WHERE reviews.ticket_id = flight.ticket
          AND (findings.state = 'open' OR findings.id IN (
              SELECT settled.value
              FROM events, json_each(events.payload, '$.findings') AS settled
              WHERE events.ticket_id = flight.ticket
                AND events.name = 'findings.settled'
                AND events.at >= flight.since))
        ORDER BY findings.id))
FROM (
    SELECT newest.job, newest.ticket,
           COALESCE(handoffs.at, verify.briefed_at, verify.started_at) AS since
    FROM (SELECT MAX(jobs.id) AS job, runs.ticket_id AS ticket
          FROM jobs JOIN runs ON runs.id = jobs.run_id
          WHERE jobs.kind = 'verify' GROUP BY runs.ticket_id) AS newest
    JOIN jobs AS verify ON verify.id = newest.job
    LEFT JOIN handoffs ON handoffs.job = newest.job
    WHERE NOT EXISTS (
        SELECT 1 FROM events
        WHERE events.ticket_id = newest.ticket AND events.name = 'verify.done'
          AND json_extract(events.payload, '$.job') = newest.job)
) AS flight
WHERE jobs.id = flight.job;
