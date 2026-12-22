-- One failed-twice alert per failing role (console-api.md, Alerts a role
-- acts on): the pieces of work each alert counts, and its one reminder.
CREATE TABLE alert_work (
    id INTEGER PRIMARY KEY,
    alert INTEGER NOT NULL REFERENCES role_alerts(id),
    -- The ticket or thread; each counts once.
    work TEXT NOT NULL,
    -- The line written in the alert's thread, for a later owner's card.
    line TEXT,
    at INTEGER NOT NULL
);
CREATE INDEX alert_work_by_alert ON alert_work (alert, work);
ALTER TABLE role_alerts ADD COLUMN reminded_at INTEGER;

-- An alert already open counts the work it was raised for, named as
-- `alert_work_of` names it: the ticket, else the thread, else the subject,
-- which follows 'activation-failed <role> ' in the key. A role with several
-- open keeps the oldest: `gather_failing` moves the others' work to it.
WITH open_alerts AS (
    SELECT id, ticket, at,
        substr(key, 19 + instr(substr(key, 19), ' ')) AS subject
    FROM role_alerts
    WHERE kind = 'activation_failed' AND ended_at IS NULL
), subjects AS (
    SELECT id, ticket, at, subject,
        CASE WHEN subject LIKE 'topic:%' OR subject LIKE 'post:%'
            THEN CAST(substr(subject, instr(subject, ':') + 1) AS INTEGER)
        END AS post
    FROM open_alerts
)
INSERT INTO alert_work (alert, work, at)
SELECT id,
    COALESCE(
        't-' || ticket,
        'thread ' || COALESCE((SELECT topic FROM posts WHERE posts.id = post), post),
        subject
    ),
    at
FROM subjects ORDER BY id;
