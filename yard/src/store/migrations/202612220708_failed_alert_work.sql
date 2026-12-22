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

-- An alert already open counts the work it was raised for, and is not
-- reminded: it was raised before there was a reminder.
INSERT INTO alert_work (alert, work, at)
SELECT id, COALESCE('t-' || ticket, key), at FROM role_alerts
WHERE kind = 'activation_failed' AND ended_at IS NULL;
UPDATE role_alerts SET reminded_at = at
WHERE kind = 'activation_failed' AND ended_at IS NULL;
