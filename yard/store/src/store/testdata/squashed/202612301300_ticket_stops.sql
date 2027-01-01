-- Each ticket's open stop, kept as its events are written, so reading where
-- it stands stopped costs the same however long its history is (t-3081,
-- docs/design/ticket-state.md section 3). Derived: the events stay the
-- record. A ticket with no open stop has no row.
CREATE TABLE ticket_stops (
    ticket    INTEGER PRIMARY KEY,
    -- The stop event that is open.
    seq       INTEGER NOT NULL,
    -- Its `parked` reason, or `spend.stopped`.
    reason    TEXT    NOT NULL,
    -- The first stop of the unbroken run with that reason.
    since_seq INTEGER NOT NULL,
    since_at  INTEGER NOT NULL
) STRICT;

-- The events are append-only, so inserts are every change there is.
CREATE TRIGGER ticket_stop_opened AFTER INSERT ON events
WHEN NEW.ticket_id IS NOT NULL AND NEW.name IN ('parked', 'spend.stopped')
BEGIN
    INSERT INTO ticket_stops (ticket, seq, reason, since_seq, since_at)
    VALUES (
        NEW.ticket_id,
        NEW.seq,
        CASE
            WHEN NEW.name = 'spend.stopped' THEN NEW.name
            WHEN NOT json_valid(NEW.payload) THEN ''
            WHEN json_type(NEW.payload, '$.reason') = 'text'
                THEN json_extract(NEW.payload, '$.reason')
            ELSE ''
        END,
        NEW.seq,
        NEW.at
    )
    ON CONFLICT (ticket) DO UPDATE SET
        seq = excluded.seq,
        since_seq = CASE WHEN reason = excluded.reason THEN since_seq ELSE excluded.since_seq END,
        since_at = CASE WHEN reason = excluded.reason THEN since_at ELSE excluded.since_at END,
        reason = excluded.reason;
END;

CREATE TRIGGER ticket_stop_released AFTER INSERT ON events
WHEN NEW.ticket_id IS NOT NULL AND NEW.name IN ('unparked', 'close.requested')
BEGIN
    DELETE FROM ticket_stops WHERE ticket = NEW.ticket_id;
END;

-- The stops open now. A run is a stretch of stop and release records with one
-- reason (a release has none); a ticket is stopped when its last is a stop.
INSERT INTO ticket_stops (ticket, seq, reason, since_seq, since_at)
WITH records AS (
    SELECT ticket_id AS ticket, seq, at,
        CASE
            WHEN name = 'spend.stopped' THEN name
            WHEN name <> 'parked' THEN NULL
            WHEN NOT json_valid(payload) THEN ''
            WHEN json_type(payload, '$.reason') = 'text' THEN json_extract(payload, '$.reason')
            ELSE ''
        END AS reason
    FROM events
    WHERE ticket_id IS NOT NULL
        AND name IN ('parked', 'spend.stopped', 'unparked', 'close.requested')
),
changes AS (
    SELECT *, reason IS NOT lag(reason) OVER (PARTITION BY ticket ORDER BY seq) AS changed
    FROM records
),
runs AS (
    SELECT *, sum(changed) OVER (PARTITION BY ticket ORDER BY seq) AS run
    FROM changes
),
ends AS (
    SELECT *,
        first_value(seq) OVER (PARTITION BY ticket, run ORDER BY seq) AS since_seq,
        first_value(at) OVER (PARTITION BY ticket, run ORDER BY seq) AS since_at,
        row_number() OVER (PARTITION BY ticket ORDER BY seq DESC) AS back
    FROM runs
)
SELECT ticket, seq, reason, since_seq, since_at
FROM ends
WHERE back = 1 AND reason IS NOT NULL;
